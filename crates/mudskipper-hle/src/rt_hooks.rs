//! Host ray tracing's hold on the title's structure builder
//! (`MUD_RT_HOST=1`, AMD cards only; `plan-dxr-port.md`, phase 3).
//!
//! The title builds its ray-tracing structures through four exports of the
//! console's `XboxBvhBuilder.dll` (prebuild info, build batched, rehydrate
//! batched, copy), and takes and gives back the memory of every structure
//! block through two of its own functions (`xmem_alloc_wc_256_or_break`,
//! `xmem_free_bvh`). With the switch on, all four imports and both functions
//! become ours, or none of them does, as in larp (`apps/larp` `run.rs`
//! `bvh_builder`, `hooks.rs` `bvh_memory`; GPL-3.0-or-later). The checks all
//! come first: every import bound, the build's table entries, the
//! functions' entry bytes and the import slots. Only then is anything
//! written.
//!
//! The wrappers identify and count each call and hand it to the [`Answer`]
//! that is set, whose default calls the title's own builder and memory
//! functions. The allocations and frees are recorded in [`Blocks`]. Once
//! all is placed, [`install`] sets phase 5's answer
//! (`mudskipper_gpu::rt::builds`, through [`answer_with`]), which makes the
//! blocks host buffers and answers the calls with DXR builds, where the
//! card's structure memory is set up.
//!
//! Without `MUD_RT_HOST=1` nothing here runs and nothing is placed. On a
//! card that is not AMD's nothing is placed either: NVIDIA cards run larp,
//! which already does this.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use crate::bvh_probe::{self, BatchedDesc2, Inputs};

/// AMD's PCI vendor id.
const AMD_VENDOR: u32 = 0x1002;

/// The build flag that makes a build an update of an existing structure
/// (`D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PERFORM_UPDATE`).
pub const PERFORM_UPDATE: u32 = 0x20;

/// The inputs' type of a top level
/// (`D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_TOP_LEVEL`).
const TOP_LEVEL: u32 = 0;

/// The four exports' names in the log, in the order of
/// [`bvh_probe::originals`].
pub(crate) const IMPORT_NAMES: [&str; 4] = ["build batched", "copy", "rehydrate batched", "prebuild info"];

/// Whether `MUD_RT_HOST=1` is set.
pub fn wanted() -> bool {
    std::env::var("MUD_RT_HOST").is_ok_and(|v| v.trim() == "1")
}

/// Whether host ray tracing may take the builder on a card of PCI vendor
/// `vendor` (`None`: no hardware card found). Only AMD cards: NVIDIA cards
/// run larp, which does this already.
pub(crate) fn card_allows(vendor: Option<u32>) -> Result<(), &'static str> {
    match vendor {
        Some(AMD_VENDOR) => Ok(()),
        Some(_) => Err("the card is not AMD's (NVIDIA cards run larp, which builds the structures itself)"),
        None => Err("no hardware card was found"),
    }
}

/// Whether the switch is on and the card allows it, asked once. The first
/// time it is asked with the switch on but the card not allowing it, one
/// line says why host ray tracing stays off.
pub fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        if !wanted() {
            return false;
        }
        #[cfg(windows)]
        let vendor = crate::maker::pc().card.as_ref().map(|c| c.0);
        #[cfg(not(windows))]
        let vendor = None;
        match card_allows(vendor) {
            Ok(()) => true,
            Err(why) => {
                tracing::warn!("host ray tracing (MUD_RT_HOST): off, nothing placed: {why}");
                false
            }
        }
    })
}

/// Set once the four imports and both memory functions are ours.
static ACTIVE: AtomicBool = AtomicBool::new(false);

/// Whether the four imports and both memory functions are ours: only then
/// do the wrappers hand calls to the [`Answer`].
pub fn active() -> bool {
    ACTIVE.load(Ordering::Acquire)
}

// ----- The seam the later phases fill -----

/// `XboxBvhBuilder::GetRaytracingAccelerationStructurePrebuildInfo(this,
/// inputs, stream, info)`: `info` gets the result, scratch and update
/// scratch sizes (24 bytes) for the D3D12 inputs at `inputs`.
pub type PrebuildFn = extern "system" fn(usize, *const u8, *const u8, *mut u8);
/// `XboxBvhBuilder::BuildRaytracingAccelerationStructureBatched2X(this, list,
/// count, descs)`: `count` batched descriptions of 80 bytes each.
pub type BuildFn = extern "system" fn(usize, usize, u32, *const u8);
/// `XboxBvhBuilder::RehydrateRaytracingAccelerationStructureBatched2X(this,
/// list, count, descs, cpu)`: `count` build descriptions of 48 bytes each,
/// and the CPU addresses of the packed sources; an HRESULT.
pub type RehydrateFn = extern "system" fn(usize, usize, u32, *const u8, *const u64) -> i32;
/// `XboxBvhBuilder::CopyRaytracingAccelerationStructure(this, list, dest,
/// source, mode)`.
pub type CopyFn = extern "system" fn(usize, usize, u64, u64, u32);

/// What answers the title's calls while [`active`]. Each builder entry gets
/// the call's arguments and, last, the DLL's own function. `block` gets the
/// size asked and the title's own `xmem_alloc_wc_256_or_break`, and returns
/// the block's address. `freed` gets the address given back and the length
/// of the block recorded there (0 when it is not a recorded block), and
/// returns whether the title's own `xmem_free_bvh` is to run.
///
/// Every argument is a plain number, pointer or function type, so code in
/// another crate (mudskipper-gpu's `rt`) can supply these functions without
/// naming a type of this crate.
#[derive(Clone, Copy)]
pub struct Answer {
    pub prebuild: fn(usize, *const u8, *const u8, *mut u8, PrebuildFn),
    pub build: fn(usize, usize, u32, *const u8, BuildFn),
    pub rehydrate: fn(usize, usize, u32, *const u8, *const u64, RehydrateFn) -> i32,
    pub copy: fn(usize, usize, u64, u64, u32, CopyFn),
    pub block: fn(u64, &dyn Fn(u64) -> u64) -> u64,
    pub freed: fn(u64, u64) -> bool,
}

/// The answer of this phase: the title's own builder and memory functions.
pub const PASS_THROUGH: Answer = Answer {
    prebuild: |this, inputs, stream, info, dll| dll(this, inputs, stream, info),
    build: |this, list, count, descs, dll| dll(this, list, count, descs),
    rehydrate: |this, list, count, descs, cpu, dll| dll(this, list, count, descs, cpu),
    copy: |this, list, dest, source, mode, dll| dll(this, list, dest, source, mode),
    block: |size, title| title(size),
    freed: |_, _| true,
};

static ANSWER: OnceLock<Answer> = OnceLock::new();

/// Sets what answers the title's calls from now on, once (before the title
/// runs). False if an answer was set already, which then stays.
pub fn answer_with(answer: Answer) -> bool {
    ANSWER.set(answer).is_ok()
}

fn answer() -> &'static Answer {
    ANSWER.get().unwrap_or(&PASS_THROUGH)
}

// ----- Identifying and counting the calls -----

/// What a build of one structure is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuildKind {
    /// A top level (instances), else a bottom level (geometries).
    pub top: bool,
    /// An update (flag [`PERFORM_UPDATE`]), else a build afresh.
    pub update: bool,
}

/// The kind of a build whose inputs have type `kind` and flags `flags`.
pub fn build_kind(kind: u32, flags: u32) -> BuildKind {
    BuildKind { top: kind == TOP_LEVEL, update: flags & PERFORM_UPDATE != 0 }
}

/// The calls counted since the start, by kind.
#[derive(Default)]
pub struct Calls {
    pub prebuild_top: AtomicU64,
    pub prebuild_bottom: AtomicU64,
    pub build_batches: AtomicU64,
    pub bottom_built: AtomicU64,
    pub bottom_updated: AtomicU64,
    pub top_built: AtomicU64,
    pub top_updated: AtomicU64,
    pub rehydrate_batches: AtomicU64,
    pub rehydrated: AtomicU64,
    /// Copies by mode: clone, compact, any other.
    pub copies: [AtomicU64; 3],
}

impl Calls {
    /// Counts one batch of builds.
    fn builds(&self, descs: &[BatchedDesc2]) {
        self.build_batches.fetch_add(1, Ordering::Relaxed);
        for d in descs {
            let k = build_kind(d.desc.inputs.kind, d.desc.inputs.flags);
            let counter = match (k.top, k.update) {
                (false, false) => &self.bottom_built,
                (false, true) => &self.bottom_updated,
                (true, false) => &self.top_built,
                (true, true) => &self.top_updated,
            };
            counter.fetch_add(1, Ordering::Relaxed);
        }
    }
}

static CALLS: OnceLock<Calls> = OnceLock::new();

/// The calls counted since the start (for the recorder of a later phase).
pub fn calls() -> &'static Calls {
    CALLS.get_or_init(Calls::default)
}

/// Says the first call of each of the four reaching the seam, once each.
fn first_call(which: usize) {
    static SAID: [AtomicBool; 4] = [const { AtomicBool::new(false) }; 4];
    if !SAID[which].swap(true, Ordering::Relaxed) {
        tracing::info!("host ray tracing (MUD_RT_HOST): the title's first {} call reached the seam", IMPORT_NAMES[which]);
    }
}

/// The prebuild info wrapper's part while [`active`].
pub(crate) fn prebuild(this: usize, inputs: *const u8, stream: *const u8, info: *mut u8, dll: PrebuildFn) {
    if !inputs.is_null() {
        // SAFETY: the title's inputs, 24 bytes valid for the call.
        let i = unsafe { inputs.cast::<Inputs>().read_unaligned() };
        let c = calls();
        let counter = if build_kind(i.kind, i.flags).top { &c.prebuild_top } else { &c.prebuild_bottom };
        counter.fetch_add(1, Ordering::Relaxed);
    }
    first_call(bvh_probe::PREBUILD);
    (answer().prebuild)(this, inputs, stream, info, dll)
}

/// The build batched wrapper's part while [`active`].
pub(crate) fn build(this: usize, list: usize, count: u32, descs: *const u8, dll: BuildFn) {
    if !descs.is_null() && count < 1 << 20 {
        // SAFETY: the title passes `count` descriptions, valid for the call.
        let all = unsafe { std::slice::from_raw_parts(descs.cast::<BatchedDesc2>(), count as usize) };
        calls().builds(all);
    }
    first_call(bvh_probe::BUILD);
    (answer().build)(this, list, count, descs, dll)
}

/// The rehydrate batched wrapper's part while [`active`].
pub(crate) fn rehydrate(this: usize, list: usize, count: u32, descs: *const u8, cpu: *const u64, dll: RehydrateFn) -> i32 {
    let c = calls();
    c.rehydrate_batches.fetch_add(1, Ordering::Relaxed);
    c.rehydrated.fetch_add(u64::from(count), Ordering::Relaxed);
    first_call(bvh_probe::REHYDRATE);
    (answer().rehydrate)(this, list, count, descs, cpu, dll)
}

/// The copy wrapper's part while [`active`].
pub(crate) fn copy(this: usize, list: usize, dest: u64, source: u64, mode: u32, dll: CopyFn) {
    calls().copies[(mode as usize).min(2)].fetch_add(1, Ordering::Relaxed);
    first_call(bvh_probe::COPY);
    (answer().copy)(this, list, dest, source, mode, dll)
}

// ----- The structure memory's bookkeeping -----

/// What a free of structure memory gave back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Freed {
    /// A null address.
    Null,
    /// A range the title's arena handed out, of that many bytes.
    ArenaRange(u64),
    /// A block `xmem_alloc_wc_256_or_break` made, of that many bytes.
    Block(u64),
    /// Neither: memory no record knows.
    Neither,
}

/// The blocks of structure memory the title holds, as the two detoured
/// functions saw them made and given back, with running totals. The later
/// phases make each block a host buffer.
#[derive(Debug, Default)]
pub struct Blocks {
    /// The live blocks: address and size.
    live: BTreeMap<u64, u64>,
    pub made: u64,
    pub made_bytes: u64,
    /// Allocations that returned null.
    pub failed: u64,
    pub freed: u64,
    pub freed_bytes: u64,
    pub arena_ranges_freed: u64,
    pub arena_bytes_freed: u64,
    pub unknown_freed: u64,
}

impl Blocks {
    /// Records the block of `size` bytes made at `at` (0: none was made).
    pub fn allocated(&mut self, at: u64, size: u64) {
        if at == 0 {
            self.failed += 1;
            return;
        }
        self.made += 1;
        self.made_bytes += size;
        self.live.insert(at, size);
    }

    /// Records that `at` was given back. `arena_len` is the size of the
    /// range the title's arena handed out at `at` (0 when it handed out
    /// none there). The arena is asked first, as larp does: the arena's own
    /// block begins at the address of the first range it can hand out, and
    /// the arena's size entry tells the two apart.
    pub fn freed(&mut self, at: u64, arena_len: u64) -> Freed {
        if at == 0 {
            return Freed::Null;
        }
        if arena_len != 0 {
            self.arena_ranges_freed += 1;
            self.arena_bytes_freed += arena_len;
            return Freed::ArenaRange(arena_len);
        }
        match self.live.remove(&at) {
            Some(len) => {
                self.freed += 1;
                self.freed_bytes += len;
                Freed::Block(len)
            }
            None => {
                self.unknown_freed += 1;
                Freed::Neither
            }
        }
    }

    /// The live blocks, by address: address and size.
    pub fn live(&self) -> impl Iterator<Item = (u64, u64)> + '_ {
        self.live.iter().map(|(&at, &len)| (at, len))
    }

    /// The bytes of the live blocks.
    pub fn live_bytes(&self) -> u64 {
        self.live.values().sum()
    }

    /// The live block that holds address `at`: its address and size.
    pub fn holding(&self, at: u64) -> Option<(u64, u64)> {
        let (&start, &len) = self.live.range(..=at).next_back()?;
        (at < start + len).then_some((start, len))
    }
}

static BLOCKS: Mutex<Blocks> = Mutex::new(Blocks {
    live: BTreeMap::new(),
    made: 0,
    made_bytes: 0,
    failed: 0,
    freed: 0,
    freed_bytes: 0,
    arena_ranges_freed: 0,
    arena_bytes_freed: 0,
    unknown_freed: 0,
});

/// Runs `f` on the bookkeeping of the structure memory. Do not call the
/// title's arena ([`handed_out`], [`in_arena`]) inside `f`: those take a
/// lock of the title's.
pub fn with_blocks<R>(f: impl FnOnce(&Blocks) -> R) -> R {
    // (Auto-deref, as CI's clippy asks, 2026-12-06.)
    f(&BLOCKS.lock().unwrap_or_else(|e| e.into_inner()))
}

// ----- The title's structure arena -----

/// The address of the title's global `g_mem_bvh_arena_q` (0: not known).
static ARENA: AtomicUsize = AtomicUsize::new(0);

/// The arena object the global at `global` holds and its vtable entry at
/// byte offset `slot`; `None` without one (the global not known, no arena
/// made yet, or after the device's end).
///
/// # Safety
/// `global` is 0 or the address of a readable pointer that is null or an
/// object whose first qword is a vtable with an entry at `slot`.
unsafe fn arena_entry(global: usize, slot: usize) -> Option<(usize, usize)> {
    if global == 0 {
        return None;
    }
    // SAFETY: by the contract.
    unsafe {
        let arena = (global as *const usize).read_unaligned();
        if arena == 0 {
            return None;
        }
        let vtable = (arena as *const usize).read_unaligned();
        if vtable == 0 {
            return None;
        }
        let entry = ((vtable + slot) as *const usize).read_unaligned();
        (entry != 0).then_some((arena, entry))
    }
}

/// The size of the range the arena held by the global at `global` handed
/// out at `at` (its vtable's +0x48, (this, address)), 0 for an address it
/// did not hand out or without an arena.
///
/// # Safety
/// As [`arena_entry`], with the entry a function of that signature.
unsafe fn handed_out_by(global: usize, at: u64) -> u64 {
    // SAFETY: by the contract.
    let Some((arena, entry)) = (unsafe { arena_entry(global, 0x48) }) else { return 0 };
    // SAFETY: the allocator's size entry, called as the title calls it.
    let size: extern "system" fn(usize, u64) -> u64 = unsafe { std::mem::transmute(entry) };
    size(arena, at)
}

/// Whether `at` lies in the block of the arena held by the global at
/// `global` (its vtable's +0xC0, (this, address)); false without an arena.
///
/// # Safety
/// As [`arena_entry`], with the entry a function of that signature.
unsafe fn in_arena_of(global: usize, at: u64) -> bool {
    // SAFETY: by the contract.
    let Some((arena, entry)) = (unsafe { arena_entry(global, 0xC0) }) else { return false };
    // SAFETY: the allocator's owns entry, called as `xmem_free_bvh` calls it.
    let owns: extern "system" fn(usize, u64) -> u8 = unsafe { std::mem::transmute(entry) };
    owns(arena, at) != 0
}

/// The size of the range the title's structure arena handed out at `at`, 0
/// for an address it did not hand out or without an arena. The arena takes
/// a lock of the title's: call it with no lock of ours held.
pub fn handed_out(at: u64) -> u64 {
    // SAFETY: the global is the title's arena global of this build, set by
    // `install`, or 0.
    unsafe { handed_out_by(ARENA.load(Ordering::Acquire), at) }
}

/// Whether `at` lies in the title's structure arena's block; false without
/// an arena. A lock of the title's, as [`handed_out`].
pub fn in_arena(at: u64) -> bool {
    // SAFETY: as in `handed_out`.
    unsafe { in_arena_of(ARENA.load(Ordering::Acquire), at) }
}

/// The size of the arena's range at `at` if `at` lies in its block and it
/// handed a range out there, else 0 (what [`Blocks::freed`] takes).
fn arena_range(at: u64) -> u64 {
    if at != 0 && in_arena(at) { handed_out(at) } else { 0 }
}

// ----- The two memory detours -----

/// `xmem_alloc_wc_256_or_break` and `xmem_free_bvh` as they were.
static BVH_ALLOC: AtomicUsize = AtomicUsize::new(0);
static BVH_FREE: AtomicUsize = AtomicUsize::new(0);

/// In place of `xmem_alloc_wc_256_or_break(size)`: the block the answer
/// makes (in this phase the title's own function's), recorded.
#[cfg(windows)]
extern "system" fn bvh_alloc(size: u64) -> u64 {
    let title = |size: u64| {
        // SAFETY: the function as it was, which takes the size and returns
        // the address; set before the detour could be reached.
        let original: extern "system" fn(u64) -> u64 = unsafe { std::mem::transmute(BVH_ALLOC.load(Ordering::Acquire)) };
        original(size)
    };
    let at = if active() { (answer().block)(size, &title) } else { title(size) };
    BLOCKS.lock().unwrap_or_else(|e| e.into_inner()).allocated(at, size);
    at
}

/// In place of `xmem_free_bvh(memory)`: the free is recorded, then the
/// title's own function gives the memory back unless the answer says not
/// to. The function returns nothing its callers read, so 0 stands for it
/// when it does not run.
#[cfg(windows)]
extern "system" fn bvh_freed(memory: u64) -> u64 {
    // The arena first, with no lock of ours held: it takes the title's.
    let arena_len = if active() { arena_range(memory) } else { 0 };
    let freed = BLOCKS.lock().unwrap_or_else(|e| e.into_inner()).freed(memory, arena_len);
    if freed == Freed::Neither {
        static SAID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        if SAID.fetch_add(1, Ordering::Relaxed) < 8 {
            tracing::warn!(
                at = format_args!("{memory:#x}"),
                "host ray tracing (MUD_RT_HOST): the title frees structure memory that is neither a range its arena \
                 handed out nor a block it was given; its own function frees it (the first 8 are said)"
            );
        }
    }
    let block_len = if let Freed::Block(len) = freed { len } else { 0 };
    let run = !active() || (answer().freed)(memory, block_len);
    if !run {
        return 0;
    }
    // SAFETY: the function as it was, which takes the address; its `rax` is
    // passed back.
    let original: extern "system" fn(u64) -> u64 = unsafe { std::mem::transmute(BVH_FREE.load(Ordering::Acquire)) };
    original(memory)
}

// ----- Placing it all, or nothing -----

/// A title function to detour: where it is and its first instructions
/// (`mudskipper_game::hooks::Function`).
#[derive(Debug, Clone, Copy)]
pub struct Entry {
    pub rva: usize,
    pub entry: &'static [u8],
    pub rip_relative: &'static [usize],
}

/// What the build's hook table names for host ray tracing
/// (`mudskipper_game::hooks::Hooks` `bvh_alloc`, `bvh_free`, `bvh_arena`).
#[derive(Debug, Clone, Copy)]
pub struct Targets {
    pub alloc: Entry,
    pub free: Entry,
    /// Offset in the image of `g_mem_bvh_arena_q`.
    pub arena: usize,
}

/// The DLL's four functions as the title's imports were bound, if every one
/// was; else the name of the first that was not.
pub(crate) fn all_four(originals: [usize; 4]) -> Result<[usize; 4], &'static str> {
    match originals.iter().position(|&at| at == 0) {
        Some(i) => Err(IMPORT_NAMES[i]),
        None => Ok(originals),
    }
}

/// Whether the image at `base`, `size` bytes long, holds each function's
/// entry bytes; else what differs.
///
/// # Safety
/// The image is mapped and readable at `base` for `size` bytes.
pub(crate) unsafe fn entries_match(base: usize, size: usize, functions: &[(&str, &Entry)]) -> Result<(), String> {
    for (name, f) in functions {
        if f.entry.len() < 5 || f.rva.checked_add(f.entry.len()).is_none_or(|end| end > size) {
            return Err(format!("{name} at title+{:#x} lies outside the image", f.rva));
        }
        // SAFETY: inside the mapped image, by the contract.
        let there = unsafe { std::slice::from_raw_parts((base + f.rva) as *const u8, f.entry.len()) };
        if there != f.entry {
            return Err(format!("{name} at title+{:#x} is not the code the hook was written for (another build?)", f.rva));
        }
    }
    Ok(())
}

/// The image's import address table: its offset and length in bytes, from
/// the headers at its start.
pub(crate) fn iat_range(headers: &[u8], size: usize) -> Option<(usize, usize)> {
    use mudskipper_pe::layout;
    let at = layout::data_directory_offset(headers, layout::dir::IAT)?;
    let rva = layout::read_u32(headers, at)? as usize;
    let len = layout::read_u32(headers, at + 4)? as usize;
    (rva != 0 && len >= 8 && rva.checked_add(len).is_some_and(|end| end <= size)).then_some((rva, len))
}

/// The writes that take the four imports: for each slot of the import
/// address table `iat` that holds one of the DLL's functions `originals[i]`,
/// its index, that function and our wrapper `wrappers[i]`. A slot that
/// holds the wrapper already (the probe's, `MUD_BVH_PROBE`) is taken. If
/// any of the four has no slot, no write at all: the name of the first.
pub(crate) fn take_plan(iat: &[u64], originals: [usize; 4], wrappers: [usize; 4]) -> Result<Vec<(usize, usize, usize)>, &'static str> {
    let mut writes = Vec::new();
    for i in 0..4 {
        let mut slots = 0;
        for (slot, &held) in iat.iter().enumerate() {
            if held as usize == originals[i] {
                writes.push((slot, originals[i], wrappers[i]));
                slots += 1;
            } else if held as usize == wrappers[i] {
                slots += 1;
            }
        }
        if slots == 0 {
            return Err(IMPORT_NAMES[i]);
        }
    }
    Ok(writes)
}

/// Places host ray tracing's hold on the structure builder in the image at
/// `base` (`size` bytes), with `targets` from the build's hook table (`None`:
/// the table has none for this build): the two memory detours and the four
/// imports, all or none, and says so in the log. Nothing at all without
/// `MUD_RT_HOST=1` on an AMD card.
///
/// # Safety
/// The image is mapped at `base`, `size` long, its imports are bound, and
/// none of its code has run.
#[cfg(windows)]
pub unsafe fn install(targets: Option<Targets>, base: usize, size: usize) {
    if !on() {
        return;
    }
    // SAFETY: by the contract.
    match unsafe { place(targets, base, size) } {
        Ok(()) => {
            // Phase 5: the card builds the structures (`mudskipper_gpu::rt::builds`)
            // where its structure memory is set up; else every call passes through.
            let built = mudskipper_gpu::rt::builds::install(mudskipper_gpu::rt::builds::Arena { handed_out, in_arena })
                && answer_with(Answer {
                    prebuild: mudskipper_gpu::rt::builds::prebuild,
                    build: mudskipper_gpu::rt::builds::build,
                    rehydrate: mudskipper_gpu::rt::builds::rehydrate,
                    copy: mudskipper_gpu::rt::builds::copy,
                    block: mudskipper_gpu::rt::builds::block,
                    freed: mudskipper_gpu::rt::builds::freed,
                });
            tracing::info!(
                "host ray tracing (MUD_RT_HOST): placed: the structure builder's four imports (prebuild info, build \
                 batched, rehydrate batched, copy) and its memory's two functions (xmem_alloc_wc_256_or_break, \
                 xmem_free_bvh); {}",
                if built { "the card builds the structures through DXR" } else { "every call passes through to the title's own builder" }
            );
        }
        Err(why) => tracing::warn!("host ray tracing (MUD_RT_HOST): off, {why}"),
    }
}

/// [`install`]'s work; what was not done and why on an error.
///
/// # Safety
/// As [`install`].
#[cfg(windows)]
unsafe fn place(targets: Option<Targets>, base: usize, size: usize) -> Result<(), String> {
    let originals = all_four(bvh_probe::originals())
        .map_err(|name| format!("nothing placed: the title has no bound import of the builder's {name}"))?;
    let t = targets.ok_or("nothing placed: the hook table has no structure memory functions for this build of the title")?;
    let functions = [("xmem_alloc_wc_256_or_break", &t.alloc), ("xmem_free_bvh", &t.free)];
    // SAFETY: the image is mapped at `base`, `size` long, by the contract.
    unsafe { entries_match(base, size, &functions) }.map_err(|why| format!("nothing placed: {why}"))?;
    if t.arena + 8 > size {
        return Err(format!("nothing placed: the arena global at title+{:#x} lies outside the image", t.arena));
    }
    // SAFETY: the headers are the image's first bytes, mapped.
    let headers = unsafe { std::slice::from_raw_parts(base as *const u8, size.min(0x1000)) };
    let (iat_rva, iat_len) = iat_range(headers, size).ok_or("nothing placed: the image has no import address table")?;
    // SAFETY: inside the mapped image, checked by `iat_range`.
    let iat = unsafe { std::slice::from_raw_parts((base + iat_rva) as *const u64, iat_len / 8) };
    let writes = take_plan(iat, originals, bvh_probe::wrappers())
        .map_err(|name| format!("nothing placed: no import slot holds the builder's {name}"))?;
    // Everything checked: the detours, then the imports.
    let detours = [
        (functions[0].0, &t.alloc, bvh_alloc as *const () as usize, &BVH_ALLOC),
        (functions[1].0, &t.free, bvh_freed as *const () as usize, &BVH_FREE),
    ];
    for (n, (name, f, hook, original)) in detours.into_iter().enumerate() {
        // SAFETY: the table is for this exact image (its hash, and the entry
        // compared above), mapped at `base`, and no title code runs yet; each
        // hook has its function's signature.
        if let Err(e) = unsafe { mudskipper_loader::detour(base + f.rva, f.entry, f.rip_relative, hook, original) } {
            return Err(if n == 0 {
                format!("nothing placed: {name} at title+{:#x} not placed: {e}", f.rva)
            } else {
                format!(
                    "{name} at title+{:#x} not placed: {e}; xmem_alloc_wc_256_or_break stays detoured and runs as it \
                     was, and no import is taken",
                    f.rva
                )
            });
        }
    }
    let slot_at = |slot: usize| base + iat_rva + slot * 8;
    for (n, &(slot, from, to)) in writes.iter().enumerate() {
        // SAFETY: a slot of the mapped image's import address table, holding
        // `from` (compared before the write); no title code runs yet.
        if let Err(e) = unsafe { mudskipper_loader::patch(slot_at(slot), &from.to_le_bytes(), &to.to_le_bytes()) } {
            for &(slot, from, to) in writes[..n].iter().rev() {
                // SAFETY: as above, putting back what was there.
                let _ = unsafe { mudskipper_loader::patch(slot_at(slot), &to.to_le_bytes(), &from.to_le_bytes()) };
            }
            return Err(format!(
                "an import slot at title+{:#x} not written: {e}; no import is taken, and the two memory functions \
                 stay detoured and run as they were",
                iat_rva + slot * 8
            ));
        }
    }
    ARENA.store(base + t.arena, Ordering::Release);
    ACTIVE.store(true, Ordering::Release);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_amd_card_allows_it() {
        assert!(card_allows(Some(0x1002)).is_ok());
        assert!(card_allows(Some(0x10de)).is_err());
        assert!(card_allows(Some(0x8086)).is_err());
        assert!(card_allows(None).is_err());
    }

    #[test]
    fn all_four_imports_or_none() {
        assert_eq!(all_four([1, 2, 3, 4]), Ok([1, 2, 3, 4]));
        for missing in 0..4 {
            let mut originals = [1, 2, 3, 4];
            originals[missing] = 0;
            assert_eq!(all_four(originals), Err(IMPORT_NAMES[missing]));
        }
    }

    #[test]
    fn the_import_slots_are_all_taken_or_none_is() {
        let originals = [0x100, 0x200, 0x300, 0x400];
        let wrappers = [0x1100, 0x1200, 0x1300, 0x1400];
        // Every import bound once, and the build twice (another slot).
        let iat = [0x100, 7, 0x200, 0x300, 0x400, 0, 0x100];
        let plan = take_plan(&iat, originals, wrappers).unwrap();
        assert_eq!(plan, vec![(0, 0x100, 0x1100), (6, 0x100, 0x1100), (2, 0x200, 0x1200), (3, 0x300, 0x1300), (4, 0x400, 0x1400)]);
        // The probe's wrappers already in three slots: only the prebuild's
        // is written.
        let iat = [0x1100, 0x1200, 0x1300, 0x400];
        assert_eq!(take_plan(&iat, originals, wrappers).unwrap(), vec![(3, 0x400, 0x1400)]);
        // One missing: no write at all.
        let iat = [0x100, 0x200, 0x300];
        assert_eq!(take_plan(&iat, originals, wrappers), Err("prebuild info"));
        let iat = [0x100, 0x300, 0x400];
        assert_eq!(take_plan(&iat, originals, wrappers), Err("copy"));
    }

    #[test]
    fn an_update_is_a_build_with_flag_0x20() {
        assert_eq!(build_kind(1, 0), BuildKind { top: false, update: false });
        assert_eq!(build_kind(1, 0x20 | 0x1), BuildKind { top: false, update: true });
        assert_eq!(build_kind(0, 0x20), BuildKind { top: true, update: true });
        assert_eq!(build_kind(0, 0x1 | 0x4 | 0x8 | 0x10), BuildKind { top: true, update: false });
        // A batch: a bottom level built, one updated, a top level updated.
        let desc = |kind: u32, flags: u32| {
            let mut d: BatchedDesc2 = unsafe { std::mem::zeroed() };
            d.desc.inputs.kind = kind;
            d.desc.inputs.flags = flags;
            d
        };
        let c = Calls::default();
        c.builds(&[desc(1, 0x1), desc(1, 0x21), desc(0, 0x20)]);
        assert_eq!(c.build_batches.load(Ordering::Relaxed), 1);
        assert_eq!(c.bottom_built.load(Ordering::Relaxed), 1);
        assert_eq!(c.bottom_updated.load(Ordering::Relaxed), 1);
        assert_eq!(c.top_built.load(Ordering::Relaxed), 0);
        assert_eq!(c.top_updated.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn entry_bytes_that_differ_are_refused() {
        let mut image = vec![0xCCu8; 0x100];
        image[0x40..0x46].copy_from_slice(&[0x48, 0x83, 0xEC, 0x28, 0xB2, 0x01]);
        image[0x80..0x85].copy_from_slice(&[0x56, 0x48, 0x83, 0xEC, 0x20]);
        let base = image.as_ptr() as usize;
        let alloc = Entry { rva: 0x40, entry: &[0x48, 0x83, 0xEC, 0x28, 0xB2, 0x01], rip_relative: &[] };
        let free = Entry { rva: 0x80, entry: &[0x56, 0x48, 0x83, 0xEC, 0x20], rip_relative: &[] };
        // SAFETY: the buffer is the "image", readable for its length.
        unsafe {
            assert!(entries_match(base, image.len(), &[("alloc", &alloc), ("free", &free)]).is_ok());
            // One byte off in the second: refused, and named.
            let other = Entry { rva: 0x81, ..free };
            let why = entries_match(base, image.len(), &[("alloc", &alloc), ("free", &other)]).unwrap_err();
            assert!(why.contains("free") && why.contains("not the code"), "{why}");
            // Beyond the image's end: refused without a read.
            let far = Entry { rva: 0xFE, ..free };
            assert!(entries_match(base, image.len(), &[("free", &far)]).unwrap_err().contains("outside"));
        }
    }

    #[test]
    fn the_import_address_table_is_found_in_the_headers() {
        use mudskipper_pe::layout;
        let mut headers = vec![0u8; 0x400];
        headers[layout::DOS_E_LFANEW..layout::DOS_E_LFANEW + 4].copy_from_slice(&0x40u32.to_le_bytes());
        let opt = layout::optional_header_offset(&headers).unwrap();
        headers[opt + layout::OPT_NUMBER_OF_RVA_AND_SIZES..][..4].copy_from_slice(&16u32.to_le_bytes());
        let at = layout::data_directory_offset(&headers, layout::dir::IAT).unwrap();
        headers[at..at + 4].copy_from_slice(&0x2000u32.to_le_bytes());
        headers[at + 4..at + 8].copy_from_slice(&0x80u32.to_le_bytes());
        assert_eq!(iat_range(&headers, 0x10000), Some((0x2000, 0x80)));
        // A table past the image's end is none.
        assert_eq!(iat_range(&headers, 0x2040), None);
    }

    #[test]
    fn allocations_and_frees_are_recorded() {
        let mut b = Blocks::default();
        b.allocated(0x10_0000, 0x4000);
        b.allocated(0x20_0000, 0x100);
        b.allocated(0, 0x800);
        assert_eq!((b.made, b.made_bytes, b.failed), (2, 0x4100, 1));
        assert_eq!(b.live_bytes(), 0x4100);
        assert_eq!(b.holding(0x10_3FFF), Some((0x10_0000, 0x4000)));
        assert_eq!(b.holding(0x10_4000), None);
        assert_eq!(b.holding(0xF_FFFF), None);
        // A range the arena handed out, inside the first block: the arena's.
        assert_eq!(b.freed(0x10_0100, 0x200), Freed::ArenaRange(0x200));
        // The arena's block itself, where the arena hands out nothing.
        assert_eq!(b.freed(0x10_0000, 0), Freed::Block(0x4000));
        assert_eq!(b.freed(0x10_0000, 0), Freed::Neither);
        assert_eq!(b.freed(0, 0), Freed::Null);
        assert_eq!(b.freed(0x20_0000, 0), Freed::Block(0x100));
        assert_eq!((b.freed, b.freed_bytes), (2, 0x4100));
        assert_eq!((b.arena_ranges_freed, b.arena_bytes_freed, b.unknown_freed), (1, 0x200, 1));
        assert_eq!(b.live().count(), 0);
    }

    /// A stand-in for the title's arena: its size entry hands out 0x300
    /// bytes at 0x5000; its owns entry owns 0x4000..0x8000.
    extern "system" fn size_entry(_this: usize, at: u64) -> u64 {
        if at == 0x5000 { 0x300 } else { 0 }
    }
    extern "system" fn owns_entry(_this: usize, at: u64) -> u8 {
        u8::from((0x4000..0x8000).contains(&at))
    }

    #[test]
    fn the_arena_is_asked_through_its_vtable() {
        let mut vtable = [0usize; 0x100 / 8];
        vtable[0x48 / 8] = size_entry as *const () as usize;
        vtable[0xC0 / 8] = owns_entry as *const () as usize;
        let arena: [usize; 1] = [vtable.as_ptr() as usize];
        let global: usize = arena.as_ptr() as usize;
        let global_at = (&raw const global) as usize;
        // SAFETY: the stand-in's global, object and vtable are live.
        unsafe {
            assert_eq!(handed_out_by(global_at, 0x5000), 0x300);
            assert_eq!(handed_out_by(global_at, 0x5100), 0);
            assert!(in_arena_of(global_at, 0x4000));
            assert!(!in_arena_of(global_at, 0x8000));
            // No global known, or no arena made yet: nothing is asked.
            assert_eq!(handed_out_by(0, 0x5000), 0);
            let none: usize = 0;
            assert!(!in_arena_of((&raw const none) as usize, 0x5000));
        }
    }

    static DLL_CALLS: AtomicU64 = AtomicU64::new(0);
    extern "system" fn dll_copy(_this: usize, _list: usize, _dest: u64, _source: u64, _mode: u32) {
        DLL_CALLS.fetch_add(1, Ordering::Relaxed);
    }

    #[test]
    fn the_default_answer_passes_every_call_through() {
        (PASS_THROUGH.copy)(0, 0, 0x100, 0x200, 1, dll_copy);
        assert_eq!(DLL_CALLS.load(Ordering::Relaxed), 1);
        assert_eq!((PASS_THROUGH.block)(0x40, &|size| size + 0x1000), 0x1040);
        assert!((PASS_THROUGH.freed)(0x1000, 0x40));
    }
}
