//! Host textures for the textures the title places, cut from heaps that
//! stay.
//!
//! A committed texture is an allocation of the graphics kernel's on
//! Microsoft's runtime, and the title places textures by the thousand a
//! second while it streams: a capture of a drive had 171,774 of them in
//! 150 s at 0.31 ms each on the title's render thread, 72% of the time of
//! its long frames. A texture placed in a heap that
//! is there already asks the kernel for nothing.
//!
//! The heaps and their pieces are D3D12 Memory Allocator's (`d3d12ma/`,
//! built by `build.rs`), behind the functions here: heaps of [`BLOCK`]
//! bytes in two pools of the layer's, by what they may hold
//! (`d3d12ma/shim.cpp` has why the pools are the layer's and their heaps of
//! one size), and a piece taken back when the host destroys the texture
//! placed in it (the piece is the texture's private data). With
//! `CMAC_TEX_POOLS` (default on) the textures that are no targets are split
//! further by size into pools of their own heap sizes, 32 MiB at most on a
//! card under 10 GiB ([`segregated`], [`block_size`]; from vodka
//! (skuza-oss/vodka, GPL-3.0-or-later) ed07de8, 2026-12-10).
//!
//! Whether a heap may be made for a texture is the budget's word
//! (`crate::cardmem::may_grow`): while the card's use with one more heap is
//! at or under the target, it may; from there a texture takes free space of
//! the heaps there are, which `crate::mips` holds free by dropping kept
//! textures. A texture that finds no room there has a heap made all the
//! same, counted: it is one the title shows. A texture larger than a heap
//! has a heap of its own, counted.
//!
//! A texture that takes 128 KiB or less at the default 64 KiB is placed
//! on 4 KiB instead where the host allows it and it then takes less
//! (`d3d12ma/shim.cpp` `on_4k`): the title streams tens of thousands of
//! textures smaller than 64 KiB, and at the default each takes that. They
//! have heaps of their own, so that their coming and going leaves the
//! larger textures' heaps whole spaces.
//! Counted with the budget's line (`crate::cardmem`).
//!
//! The layer lets a texture go only once the submissions that name
//! it have finished, so a piece is not taken again while the card may use
//! it. A piece holds what the texture before it held: the levels a
//! placement shows are uploaded before they are read
//! (`crate::texevents`).

use std::ffi::c_void;
use std::sync::OnceLock;

use windows::Win32::Graphics::Direct3D12::{D3D12_RESOURCE_DESC, D3D12_RESOURCE_STATES, ID3D12Resource};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter, IDXGIFactory4};
use windows::core::{HRESULT, Interface};

unsafe extern "C" {
    // (`segregated`: the size-segregated pools, `CMAC_TEX_POOLS`; vodka ed07de8, 2026-12-10.
    // `tight`: tight alignment where the device has it, `CMAC_TIGHT_ALIGNMENT`; MiniXS f3e870a,
    // 2026-12-10.)
    fn cmac_d3d12ma_create(
        device: *mut c_void,
        adapter: *mut c_void,
        block: u64,
        segregated: i32,
        tight: i32,
        // (`CMAC_RESIDENCY_PLACED_HEAPS`, `crate::residency::placed_heaps`; LarpCity #3288, 2026-12-12,
        // round 8.)
        target_priority: i32,
        heaps: *mut *mut c_void,
    ) -> HRESULT;
    fn cmac_d3d12ma_tight(heaps: *mut c_void) -> i32;
    fn cmac_d3d12ma_texture(
        heaps: *mut c_void,
        device: *mut c_void,
        desc: *const D3D12_RESOURCE_DESC,
        state: i32,
        grow: i32,
        texture: *mut *mut c_void,
        bytes: *mut u64,
        how: *mut u32,
        saved: *mut u64,
        clear: *const c_void,
    ) -> HRESULT;
    fn cmac_d3d12ma_bytes(heaps: *mut c_void, all: *mut u64, taken: *mut u64);
    fn cmac_d3d12ma_blocks(heaps: *mut c_void, count: *mut u64, bytes: *mut u64);
    // (`CMAC_TLSF_FAST_FAIL`, [`tlsf_fast_fail`]; LarpCity #3700, 2026-12-12, round 8.)
    fn cmac_d3d12ma_set_tlsf_fast_fail(on: i32);
    // (Nearly empty heaps, `crate::mips` `compact`; Darner bfa34126, 2026-12-25.)
    fn cmac_d3d12ma_heap_of(texture: *mut c_void) -> u64;
    fn cmac_d3d12ma_sparse(heaps: *mut c_void, most: u64, sparse: *mut u64, cap: u64, count: *mut u64, free: *mut u64);
    fn cmac_d3d12ma_relocate(
        heaps: *mut c_void,
        device: *mut c_void,
        old: *mut c_void,
        state: i32,
        texture: *mut *mut c_void,
        bytes: *mut u64,
    ) -> HRESULT;
}

/// `CMAC_TLSF_FAST_FAIL` (default on; `0` or `off`: the allocator's search as released): a heap with
/// no free piece large enough for a texture refuses it at once, where the allocator walked every free
/// piece of the heap first, each too small, and a texture is asked of every heap of its pool, fullest
/// first. With fragmented pools that walk was 12-64 ms inside most long frames in the source's
/// profile; it is VulkanMemoryAllocator's own fix to the same function (59734bb, its issue #343).
/// Every request is placed at the same heap and offset as before (the tests below). From LarpCity
/// (larpcity/larp, GPL-3.0) #3700 1b7272e6, by popgirl993, approved on the forge (2026-12-12, round
/// 8). The switch is ours; the source has none.
fn tlsf_fast_fail() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::perf_flags::env_bool(&ON, "CMAC_TLSF_FAST_FAIL", "texture heaps with no room refuse without a walk")
}

/// The size of a heap of the pools' on a card of 10 GiB or more: textures of
/// up to this are cut from such heaps (the allocator's own default size for
/// its heaps).
pub(crate) const BLOCK: u64 = 64 << 20;
/// The size of a heap on a smaller card. A heap goes back only when it is
/// empty, and the title's streamed textures come and go in pieces of a few
/// megabytes: on a 6 GB card in a drive, 20 heaps of 64 MB held 506 MB of
/// textures and 773 MB of free space, with the card past its budget by
/// 820 MB. Half the size leaves half as much stranded in a heap with one
/// texture left, and lets a heap empty twice as soon (upstream LarpCity #5690).
/// Vodka (skuza-oss/vodka, GPL-3.0-or-later) ed07de8 came to the same size
/// for its "8 GB VRAM size-segregated heaps" on a card whose budget is under
/// 10 GiB (`crate::cardmem::tight_budget`). No texture is placed coarser for
/// it. (Merged 2026-12-10: upstream's card-size test and vodka's budget test
/// both choose it.)
pub(crate) const SMALL_CARD_BLOCK: u64 = 32 << 20;
/// Cards under this have heaps of [`SMALL_CARD_BLOCK`].
const SMALL_CARD: u64 = 10 << 30;

/// The heap size for a card of `dedicated` bytes of its own memory (0:
/// unknown, the default) (upstream LarpCity #5690).
pub(crate) fn block_for(dedicated: u64) -> u64 {
    if dedicated != 0 && dedicated < SMALL_CARD { SMALL_CARD_BLOCK } else { BLOCK }
}

/// `CMAC_TEX_POOLS` (default on): the textures that are no targets are
/// placed in pools of their own by size, best fit (`d3d12ma/shim.cpp`); `0`
/// or `off`: the three pools of one heap size, as before. From vodka
/// (skuza-oss/vodka, GPL-3.0-or-later) ed07de8, ported 2026-12-10.
fn segregated() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::perf_flags::env_bool(&ON, "CMAC_TEX_POOLS", "placed textures in size-segregated heap pools")
}

/// `CMAC_TIGHT_ALIGNMENT` (off unless `1`, `on`, `true` or `yes`; on in MiniXS, where `0` turns it
/// off): textures that are no targets are placed with D3D12's tight alignment where the runtime and
/// the driver have it (`d3d12ma/shim.cpp` `on_tight`), in the size the device answers for that and
/// not a multiple of 64 KiB. From MiniXS (Androtim/MiniXS, GPL-3.0-or-later) f3e870a, from
/// VictoryX-dev/Revive 2b176f0 and 4087b70 (Szabolcs05), ported 2026-12-10. It cuts no texture: only
/// the padding around it. Off here until it has had a run: it changes how every streamed texture is
/// placed, on a driver feature MiniXS itself turned on only on 2026-12-10.
fn tight_alignment_asked(value: Option<&str>) -> bool {
    value.is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "on" | "true" | "yes"))
}

/// The largest heap of the pools: `CMAC_TEX_BLOCK_MB` where that is a number
/// of MB from 8 to 256, else [`SMALL_CARD_BLOCK`] on a card of under 10 GiB
/// of its own memory (`dedicated`, upstream LarpCity #5690's [`block_for`]) or,
/// with the size-segregated pools, a budget under 10 GiB (`tight_budget`,
/// vodka's test), else [`BLOCK`]. From vodka (skuza-oss/vodka,
/// GPL-3.0-or-later) ed07de8 (`select_block_size`), ported 2026-12-10, with
/// upstream's card-size test added in the merge the same day: the card's own
/// memory is known when the allocator is made, where the budget may not be
/// yet.
///
/// `roomy` ([`streaming_room`], `CMAC_TEX_BLOCK_STREAMING`): where the card
/// is not a small one and has room, [`BLOCK_STREAMING`] in place of
/// [`BLOCK`] (vodka 88d765f, 2026-12-11).
fn block_size(asked_mb: Option<&str>, segregated: bool, tight_budget: bool, dedicated: u64, roomy: bool) -> u64 {
    if let Some(mb) = asked_mb.and_then(|v| v.trim().parse::<u64>().ok()).filter(|mb| (8..=256).contains(mb)) {
        return mb << 20;
    }
    if block_for(dedicated) == SMALL_CARD_BLOCK || (segregated && tight_budget) {
        SMALL_CARD_BLOCK
    } else if roomy {
        BLOCK_STREAMING
    } else {
        BLOCK
    }
}

/// The largest heap of the pools on a card with room, so that a burst of
/// streamed textures (a busy change of scene) makes fewer heaps: each heap
/// made is a driver call that can hold up the lists' recording. The two
/// busiest pools that are no targets take half of it (`d3d12ma/shim.cpp`).
/// From vodka (skuza-oss/vodka, GPL-3.0-or-later) 88d765f, "Reduce texture
/// streaming stalls" (2026-12-11). No texture is placed coarser and no budget
/// changes: only the size of the heaps they are cut from.
const BLOCK_STREAMING: u64 = 128 << 20;

/// Whether the card has room for [`BLOCK_STREAMING`]: a budget of 6 GiB or
/// more and at least 4 GiB under the layer's target when the first streamed
/// texture is placed (vodka 88d765f's test, 2026-12-11). Unknown figures: no.
fn streaming_room(figures: Option<crate::cardmem::Figures>) -> bool {
    figures.is_some_and(|f| f.budget >= 6 << 30 && f.target().saturating_sub(f.used) >= 4 << 30)
}

/// `CMAC_TEX_BLOCK_STREAMING` (default on, as vodka 88d765f has it with no
/// switch; `0` or `off`: [`BLOCK`] as before): whether a card with room
/// takes [`BLOCK_STREAMING`] (2026-12-11).
fn streaming_blocks_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::perf_flags::env_bool(&ON, "CMAC_TEX_BLOCK_STREAMING", "larger texture heaps on a card with room")
}

/// The largest heap size of the pools, for the budget's line
/// (`crate::cardmem`); [`BLOCK`] before the first texture. (vodka ed07de8,
/// 2026-12-10: the size is chosen at the first texture now.)
pub(crate) fn block() -> u64 {
    ALLOCATOR.get().map_or(BLOCK, |a| a.block)
}

/// The allocator and its pools (the shim's `Heaps`), kept for the run, and
/// its largest heap size ([`block_size`]; vodka ed07de8, 2026-12-10).
struct Allocator {
    raw: *mut c_void,
    block: u64,
}
// SAFETY: D3D12 Memory Allocator's allocator is made for use from any
// thread (its own locks).
unsafe impl Send for Allocator {}
// SAFETY: as above.
unsafe impl Sync for Allocator {}

/// How long a failed allocator make rests before another is tried: placements come by the thousand a
/// second, and a make is a factory, adapter and allocator creation, not a per-texture retry. From
/// LarpCity (larpcity/larp, GPL-3.0) #4950 5e618172, by saurabhbhoir456 (2026-12-12, round 8).
const RETRY_AFTER_MS: u64 = 1000;

/// Whether a make may be tried at `now_ms`, the last failure at `last_fail_ms` (0: never failed)
/// (LarpCity #4950, 2026-12-12, round 8).
fn retry_due(last_fail_ms: u64, now_ms: u64) -> bool {
    last_fail_ms == 0 || now_ms.saturating_sub(last_fail_ms) >= RETRY_AFTER_MS
}

/// Milliseconds since the first ask of the cell (the retry clock's epoch) (LarpCity #4950,
/// 2026-12-12, round 8).
fn now_ms() -> u64 {
    static START: OnceLock<std::time::Instant> = OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64
}

/// `CMAC_TEXHEAP_RETRY` (default on; `0` or `off`: a failed make is final for the run, as before):
/// a failed allocator make is tried again after [`RETRY_AFTER_MS`]. Before, one failure (a factory,
/// adapter or allocator creation refused, e.g. at a moment of memory pressure) was kept for the run,
/// and no streamed texture was placed in a heap again: each was a committed resource of its own, the
/// slow path the heaps are there to spare. From LarpCity (larpcity/larp, GPL-3.0) #4950 5e618172, by
/// saurabhbhoir456 (its #4513 item 10), with its last review's fix: the failure's time is read after
/// the failed make, not before it, so a slow failure still rests a whole second (2026-12-12, round
/// 8). The switch is ours.
fn texheap_retry() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::perf_flags::env_bool(&ON, "CMAC_TEXHEAP_RETRY", "a failed texture-heap allocator make is tried again")
}

/// The allocator cell: a made allocator published for the run, or nothing while every make has
/// failed. The `OnceLock<Option<_>>` it replaces kept a failed make's `None` for the run. The made
/// allocator is leaked into the cell, never freed, as the `OnceLock` static's was. From LarpCity
/// (larpcity/larp, GPL-3.0) #4950 5e618172 (2026-12-12, round 8).
struct AllocatorCell {
    ptr: std::sync::atomic::AtomicPtr<Allocator>,
    making: std::sync::Mutex<()>,
    last_fail_ms: std::sync::atomic::AtomicU64,
}

impl AllocatorCell {
    const fn new() -> Self {
        Self {
            ptr: std::sync::atomic::AtomicPtr::new(std::ptr::null_mut()),
            making: std::sync::Mutex::new(()),
            last_fail_ms: std::sync::atomic::AtomicU64::new(0),
        }
    }

    fn get(&self) -> Option<&'static Allocator> {
        let ptr = self.ptr.load(std::sync::atomic::Ordering::Acquire);
        // SAFETY: published by `get_or_make`'s Release store after its making completed, and never
        // freed or rewritten.
        (!ptr.is_null()).then(|| unsafe { &*ptr })
    }

    /// Whether a make may be tried at `now_ms`: never failed, or (with `retry`) the last failure has
    /// rested [`RETRY_AFTER_MS`]. Without `retry` a failure is final, as with the `OnceLock`.
    fn may_make(&self, retry: bool, now_ms: u64) -> bool {
        let last = self.last_fail_ms.load(std::sync::atomic::Ordering::Relaxed);
        if retry { retry_due(last, now_ms) } else { last == 0 }
    }

    /// The allocator, made where [`Self::may_make`] allows; `now` is the retry clock, read before the
    /// make to decide and again after a failed one to date it.
    fn get_or_make(
        &self,
        retry: bool,
        now: impl Fn() -> u64,
        make: impl FnOnce() -> Option<Allocator>,
    ) -> Option<&'static Allocator> {
        if let Some(a) = self.get() {
            return Some(a);
        }
        let _guard = self.making.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(a) = self.get() {
            return Some(a);
        }
        if !self.may_make(retry, now()) {
            return None;
        }
        match make() {
            Some(a) => {
                let raw = Box::into_raw(Box::new(a));
                self.ptr.store(raw, std::sync::atomic::Ordering::Release);
                // SAFETY: just published, never freed.
                Some(unsafe { &*raw })
            }
            None => {
                // Dated when the make returned (its last review on the forge), at least 1 so that
                // `retry_due`'s never-failed 0 stays apart.
                self.last_fail_ms.store(now().max(1), std::sync::atomic::Ordering::Relaxed);
                None
            }
        }
    }
}

static ALLOCATOR: AllocatorCell = AllocatorCell::new();

fn allocator(host: &crate::host::Host) -> Option<&'static Allocator> {
    if let Some(a) = ALLOCATOR.get() {
        return Some(a);
    }
    // While a failed make rests, nothing below is asked again for each texture (LarpCity #4950,
    // 2026-12-12, round 8).
    let retry = texheap_retry();
    if !ALLOCATOR.may_make(retry, now_ms()) {
        return None;
    }
    // The heap size and the card's budget are asked before the allocator is
    // made, not inside its making: the budget's look asks this module for
    // its heaps' bytes (`crate::cardmem` `look`). (vodka ed07de8, 2026-12-10.)
    let segregated = segregated();
    let asked_mb = std::env::var("CMAC_TEX_BLOCK_MB").ok();
    let tight = segregated && crate::cardmem::tight_budget();
    // Room for the larger heaps, asked here too, outside the allocator's
    // making (vodka 88d765f, 2026-12-11).
    let roomy = streaming_blocks_on() && streaming_room(crate::cardmem::figures());
    // (MiniXS f3e870a, 2026-12-10.)
    let tight_alignment = tight_alignment_asked(std::env::var("CMAC_TIGHT_ALIGNMENT").ok().as_deref());
    // Set before the allocator is made, so every search of its heaps sees it (LarpCity #3700,
    // 2026-12-12, round 8). SAFETY: a store to one atomic of the shim's.
    unsafe { cmac_d3d12ma_set_tlsf_fast_fail(tlsf_fast_fail().into()) };
    // (A failed make is tried again after a rest: LarpCity #4950, 2026-12-12, round 8.)
    ALLOCATOR.get_or_make(retry, now_ms, || {
        // SAFETY: plain queries and object creation; the allocator
        // holds the device and the adapter it is given.
        let made = unsafe {
            (|| -> windows::core::Result<Allocator> {
                let adapter: IDXGIAdapter = CreateDXGIFactory2::<IDXGIFactory4>(DXGI_CREATE_FACTORY_FLAGS(0))?
                    .EnumAdapterByLuid(host.device.GetAdapterLuid())?;
                // The card's own memory (upstream LarpCity #5690), with vodka's
                // budget test and size override ([`block_size`], merged
                // 2026-12-10).
                let dedicated = adapter.GetDesc().map_or(0, |d| crate::hwinfo::dedicated(d.DedicatedVideoMemory as u64));
                // (`roomy`: vodka 88d765f's larger heaps, 2026-12-11.)
                let block = block_size(asked_mb.as_deref(), segregated, tight, dedicated, roomy);
                let mut allocator = std::ptr::null_mut();
                cmac_d3d12ma_create(
                    host.device.as_raw(),
                    adapter.as_raw(),
                    block,
                    segregated.into(),
                    tight_alignment.into(),
                    // The targets' heaps at the committed targets' priority, where asked for (LarpCity
                    // #3288, 2026-12-12, round 8).
                    // (2: with the heap's size, as Windows ranks targets: `crate::residency::as_windows`.)
                    i32::from(crate::residency::placed_heaps()) * (1 + i32::from(crate::residency::as_windows())),
                    &mut allocator,
                )
                .ok()?;
                // Asked for: whether the device has it is said either way (MiniXS f3e870a, 2026-12-10).
                crate::blackbox::note_memory_path(
                    "tight_alignment",
                    match (tight_alignment, tight_alignment && cmac_d3d12ma_tight(allocator) != 0) {
                        (false, _) => "off",
                        (true, true) => "in use",
                        (true, false) => "asked, not on this driver",
                    },
                );
                if tight_alignment {
                    if cmac_d3d12ma_tight(allocator) != 0 {
                        tracing::info!(
                            "placed textures: tight alignment in use (CMAC_TIGHT_ALIGNMENT=1): textures that are no \
                             targets take the size the device answers for it, not a multiple of 64 KiB"
                        );
                    } else {
                        tracing::info!(
                            "placed textures: tight alignment asked for (CMAC_TIGHT_ALIGNMENT=1) and not there on \
                             this driver or runtime: textures are placed as before"
                        );
                    }
                }
                Ok(Allocator { raw: allocator, block })
            })()
        };
        match made {
            Ok(allocator) => {
                tracing::info!(
                    "placed textures: host textures cut from D3D12 Memory Allocator's heaps of {} MB at most in \
                     the layer's pools{}, a heap made while the card's budget allows",
                    allocator.block >> 20,
                    if segregated { ", by size (CMAC_TEX_POOLS)" } else { "" }
                );
                Some(allocator)
            }
            Err(e) => {
                // (Said at most once a second while it fails: LarpCity #4950, 2026-12-12, round 8.)
                tracing::error!(
                    error = %e,
                    "placed textures: no allocator for their host textures: none is made{}",
                    if retry { "; tried again after a second (CMAC_TEXHEAP_RETRY)" } else { "" }
                );
                None
            }
        }
    })
}

/// A host texture of `desc` (the host's layout) in `state`, placed in a
/// piece of a heap of the allocator's (module comment: whether one may be
/// made for it). `None`, said once, if the allocator or the host refuses
/// it. `clear`: the clear value to make it with (format first, 5 words), `None` for none (the
/// title's placed textures have none; the speed plan's p09-s3, `CMAC_AMD_CLEAR_HINT` on AMD, may
/// give one).
#[track_caller]
pub(crate) fn texture(
    host: &crate::host::Host,
    desc: *const D3D12_RESOURCE_DESC,
    state: D3D12_RESOURCE_STATES,
    clear: Option<&[u32; 5]>,
) -> Option<ID3D12Resource> {
    let clear: *const c_void = clear.map_or(std::ptr::null(), |v| std::ptr::from_ref(v).cast());
    let allocator = allocator(host)?;
    let mut texture = std::ptr::null_mut();
    let (mut bytes, mut how, mut saved) = (0u64, 0u32, 0u64);
    // (The allocator's largest heap: vodka ed07de8, 2026-12-10.)
    let grow = crate::cardmem::may_grow(allocator.block);
    // SAFETY: the allocator and the device are live; `desc` is a whole
    // description the caller holds; the out pointers are ours. (Once more where refused for want of
    // memory: `CMAC_COMMIT_GIVE_BACK`, LARP More Better v0.8.1, 2026-12-22.)
    let mut place = || unsafe {
        // (A texture placed, and the heap it may take.)
        let _making = crate::releases::making();
        cmac_d3d12ma_texture(
            allocator.raw,
            host.device.as_raw(),
            desc,
            state.0,
            grow.into(),
            &mut texture,
            &mut bytes,
            &mut how,
            &mut saved,
            clear,
        )
    };
    let made = match crate::cardmem::commit::again("a streamed texture", 0, || place().ok()) {
        Ok(()) => windows::core::HRESULT(0),
        Err(e) => e.code(),
    };
    if made.is_err() || texture.is_null() {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::error!(
                error = %windows::core::Error::from(made),
                bytes,
                "placed textures: a host texture could not be placed in a heap: none is made (said once)"
            );
        });
        return None;
    }
    match how & 3 {
        1 => crate::cardmem::add(crate::cardmem::PAST_TARGET, 1),
        2 => crate::cardmem::add(crate::cardmem::OWN_HEAP, 1),
        _ => {}
    }
    crate::cardmem::add(crate::cardmem::PLACED, 1);
    if how & 4 != 0 {
        crate::cardmem::add(crate::cardmem::PLACED_SMALL, 1);
        crate::cardmem::add(crate::cardmem::PLACED_SMALL_SAVED, saved);
    }
    crate::made::at("texture placed in a heap", bytes);
    // (sc-everything-09: the piece's size kept for `crate::texevents` `Hosted::texture`, only with
    // CMAC_AMD_ALLOC_SIZE_FROM_HEAP on an AMD card.)
    crate::amd_speed::texture_upload::placed_bytes(texture, bytes);
    // SAFETY: a reference the call gave us.
    Some(unsafe { ID3D12Resource::from_raw(texture) })
}

/// The heap a texture made by [`texture`] lies in, as a number, where its
/// textures may move ([`relocate`]); 0 otherwise. This and the two below: from
/// Darner (GPL-3.0-or-later) bfa34126, after LarpCity pull request 5691,
/// 2026-12-25.
pub(crate) fn heap_of(texture: &ID3D12Resource) -> u64 {
    // SAFETY: a live texture; its private data is read, no more.
    unsafe { cmac_d3d12ma_heap_of(texture.as_raw()) }
}

/// The heaps that hold at most `most_milli` thousandths of their size,
/// least full first (at most `cap`), and the free bytes of the others.
pub(crate) fn sparse(most_milli: u64, cap: usize) -> Option<(Vec<u64>, u64)> {
    let allocator = ALLOCATOR.get()?;
    let mut heaps = vec![0u64; cap];
    let (mut count, mut free) = (0u64, 0u64);
    // SAFETY: the allocator is live for the run; `heaps` has room for `cap`.
    unsafe { cmac_d3d12ma_sparse(allocator.raw, most_milli, heaps.as_mut_ptr(), cap as u64, &mut count, &mut free) };
    heaps.truncate(count as usize);
    Some((heaps, free))
}

/// A texture like `old`, in the copy-destination state, in the free space of
/// a heap that holds more than `old`'s, and its bytes: no heap is made for
/// it. `None`: no such room. `old` is left as it is: the caller copies it
/// and lets it go, and its heap goes with its last texture.
pub(crate) fn relocate(host: &crate::host::Host, old: &ID3D12Resource) -> Option<(ID3D12Resource, u64)> {
    use windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_STATE_COPY_DEST;
    let allocator = ALLOCATOR.get()?;
    let (mut texture, mut bytes) = (std::ptr::null_mut(), 0u64);
    // SAFETY: the allocator, the device and `old` are live; the out pointers
    // are ours.
    let made = unsafe {
        // (A texture placed, as in [`texture`].)
        let _making = crate::releases::making();
        cmac_d3d12ma_relocate(
            allocator.raw,
            host.device.as_raw(),
            old.as_raw(),
            D3D12_RESOURCE_STATE_COPY_DEST.0,
            &mut texture,
            &mut bytes,
        )
    };
    if made.is_err() || texture.is_null() {
        return None;
    }
    // SAFETY: a reference the call gave us.
    Some((unsafe { ID3D12Resource::from_raw(texture) }, bytes))
}

/// The bytes of the heaps on the card and, of them, those in pieces taken
/// (the allocator's own counts); `None` before the first texture. A piece
/// given back is free space of its heap, for the next texture: the heap
/// itself goes back to the system only when it is empty, so letting
/// textures go lowers the second figure and, as a rule, not the card's
/// memory in use.
pub(crate) fn bytes() -> Option<[u64; 2]> {
    let allocator = ALLOCATOR.get()?;
    let (mut heaps, mut taken) = (0u64, 0u64);
    // SAFETY: the allocator is live for the run; the out pointers are ours.
    unsafe { cmac_d3d12ma_bytes(allocator.raw, &mut heaps, &mut taken) };
    Some([heaps, taken])
}

/// The pools' heaps, their count and bytes, and the bytes of all the
/// allocator's heaps (the rest are heaps of one texture); `None` before
/// the first texture. A pass over the heaps: for a line, not a frame.
pub(crate) fn blocks() -> Option<[u64; 3]> {
    let allocator = ALLOCATOR.get()?;
    let (mut count, mut pooled, mut all, mut taken) = (0u64, 0u64, 0u64, 0u64);
    // SAFETY: the allocator is live for the run; the out pointers are ours.
    unsafe {
        cmac_d3d12ma_blocks(allocator.raw, &mut count, &mut pooled);
        cmac_d3d12ma_bytes(allocator.raw, &mut all, &mut taken);
    }
    Some([count, pooled, all])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// On the software device: textures of 4 MB fill one heap and a quarter of a second one; once
    /// the first has room, the second is the sparse one and its textures move into the first. From
    /// Darner bfa34126 (2026-12-25), here for the three pools of one heap size and for the pools by
    /// size, whose heaps of such textures are half as large.
    #[test]
    fn a_nearly_empty_heaps_textures_move_to_the_fuller_one() {
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
        use windows::Win32::Graphics::Direct3D12::*;
        use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};
        use windows::Win32::Graphics::Dxgi::CreateDXGIFactory1;
        // SAFETY: plain DXGI and device calls.
        let warp: IDXGIAdapter =
            unsafe { CreateDXGIFactory1::<IDXGIFactory4>().expect("factory").EnumWarpAdapter() }.expect("WARP");
        let mut device: Option<ID3D12Device> = None;
        // SAFETY: as above.
        unsafe { D3D12CreateDevice(&warp, D3D_FEATURE_LEVEL_11_0, &mut device) }.expect("device");
        let device = device.expect("device");
        for by_size in [0, 1] {
            let mut heaps = std::ptr::null_mut();
            // SAFETY: live objects and out pointers of ours, here and below. The allocator is left
            // for the process, as in the program.
            unsafe { cmac_d3d12ma_create(device.as_raw(), warp.as_raw(), BLOCK, by_size, 0, 0, &mut heaps) }
                .ok()
                .expect("heaps");
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: 1024,
                Height: 1024,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                ..Default::default()
            };
            let state = D3D12_RESOURCE_STATE_COPY_DEST.0;
            let place = || {
                let (mut t, mut bytes, mut how, mut saved) = (std::ptr::null_mut(), 0, 0, 0);
                // SAFETY: as above.
                unsafe {
                    cmac_d3d12ma_texture(heaps, device.as_raw(), &desc, state, 1, &mut t, &mut bytes, &mut how, &mut saved, std::ptr::null())
                        .ok()
                        .expect("placed");
                    (ID3D12Resource::from_raw(t), bytes)
                }
            };
            let relocate = |old: &ID3D12Resource| {
                let (mut t, mut bytes) = (std::ptr::null_mut(), 0);
                // SAFETY: as above.
                unsafe {
                    let made = cmac_d3d12ma_relocate(heaps, device.as_raw(), old.as_raw(), state, &mut t, &mut bytes);
                    made.is_ok().then(|| (ID3D12Resource::from_raw(t), bytes))
                }
            };
            let sparse = || {
                let (mut found, mut count, mut free) = ([0u64; 4], 0, 0);
                // SAFETY: as above; `found` has room for four.
                unsafe { cmac_d3d12ma_sparse(heaps, 300, found.as_mut_ptr(), 4, &mut count, &mut free) };
                (found[..count as usize].to_vec(), free)
            };
            let (first, each) = place();
            // (`shim.cpp`: up to 4 MiB in heaps of half the block where the pools are by size.)
            let heap = if by_size == 1 && each <= 4 << 20 { BLOCK / 2 } else { BLOCK };
            let fits = (heap / each) as usize;
            let mut full = vec![first];
            full.extend((1..fits).map(|_| place().0));
            let few: Vec<ID3D12Resource> = (0..fits / 4).map(|_| place().0).collect();
            let (dense, thin) = (heap_of(&full[0]), heap_of(&few[0]));
            assert!(dense != 0 && thin != 0 && dense != thin, "by size {by_size}");
            // The full heap has no room: nothing is offered, and nothing moves.
            assert_eq!(sparse(), (vec![], 0));
            assert!(relocate(&few[0]).is_none());
            full.truncate(fits - few.len());
            assert_eq!(sparse(), (vec![thin], each * few.len() as u64));
            let moved: Vec<_> = few.iter().map(|t| relocate(t).expect("room")).collect();
            assert!(moved.iter().all(|(t, bytes)| heap_of(t) == dense && *bytes == each));
            // Not out of the fuller heap.
            assert!(relocate(&full[0]).is_none());
            drop(few);
            assert_eq!(sparse(), (vec![], 0));
        }
    }

    /// Upstream LarpCity #5690 (taken 2026-12-10).
    #[test]
    fn small_cards_get_smaller_heaps() {
        assert_eq!(block_for(6 << 30), SMALL_CARD_BLOCK);
        assert_eq!(block_for(8 << 30), SMALL_CARD_BLOCK);
        assert_eq!(block_for(12 << 30), BLOCK);
        assert_eq!(block_for(0), BLOCK);
        assert_eq!(SMALL_CARD_BLOCK & 0xFFFF, 0);
    }

    /// From vodka (skuza-oss/vodka, GPL-3.0-or-later) ed07de8, with the pools'
    /// switch added and upstream's card-size test merged in (2026-12-10).
    #[test]
    fn heap_block_override_is_bounded() {
        const BIG: u64 = 16 << 30;
        // (2026-12-11: `false`, no room asked for vodka 88d765f's larger heaps.)
        assert_eq!(block_size(None, true, true, BIG, false), SMALL_CARD_BLOCK);
        assert_eq!(block_size(None, true, false, BIG, false), BLOCK);
        assert_eq!(block_size(Some(" 8 "), true, false, BIG, false), 8 << 20);
        assert_eq!(block_size(Some("256"), true, true, BIG, false), 256 << 20);
        assert_eq!(block_size(Some("7"), true, true, BIG, false), SMALL_CARD_BLOCK);
        assert_eq!(block_size(Some("257"), true, false, BIG, false), BLOCK);
        // Without the pools, the budget test does not pick the size; a card's
        // own memory under 10 GiB still does (upstream #5690).
        assert_eq!(block_size(None, false, true, BIG, false), BLOCK);
        assert_eq!(block_size(None, false, false, 8 << 30, false), SMALL_CARD_BLOCK);
        assert_eq!(block_size(Some("16"), false, true, 8 << 30, false), 16 << 20);
        // An unknown card size (0) leaves it to the budget test.
        assert_eq!(block_size(None, true, false, 0, false), BLOCK);
    }

    /// From vodka (skuza-oss/vodka, GPL-3.0-or-later) 88d765f, 2026-12-11: a
    /// card with a budget of 6 GiB or more and 4 GiB under its target takes
    /// the larger heaps; a small card, a tight budget and an asked size keep
    /// theirs, so nothing a small card gets changes.
    #[test]
    fn streaming_blocks_require_budget_and_headroom() {
        const BIG: u64 = 16 << 30;
        let card = |budget, used| Some(crate::cardmem::Figures { budget, used, system: budget });
        assert!(!streaming_room(None));
        assert!(!streaming_room(card(5 << 30, 0)));
        assert!(streaming_room(card(7 << 30, 1 << 30)));
        assert!(!streaming_room(card(7 << 30, 3 << 30)));
        assert!(!streaming_room(card(6 << 30, 8 << 30)));
        // The user's 16 GB card early in a run.
        assert!(streaming_room(card(15 << 30, 2 << 30)));
        assert_eq!(block_size(None, true, false, BIG, true), BLOCK_STREAMING);
        assert_eq!(block_size(None, false, false, BIG, true), BLOCK_STREAMING);
        assert_eq!(block_size(None, true, true, BIG, true), SMALL_CARD_BLOCK);
        assert_eq!(block_size(None, true, false, 8 << 30, true), SMALL_CARD_BLOCK);
        assert_eq!(block_size(Some(" 8 "), true, false, BIG, true), 8 << 20);
        assert_eq!(block_size(Some("257"), true, false, BIG, true), BLOCK_STREAMING);
        const { assert!(BLOCK_STREAMING > BLOCK && BLOCK_STREAMING.is_multiple_of(1 << 16)) };
    }

    /// From LarpCity (larpcity/larp, GPL-3.0) #4950 5e618172 (2026-12-12, round 8).
    #[test]
    fn a_failed_make_rests_before_the_next_try() {
        assert!(retry_due(0, 0));
        assert!(!retry_due(100, 1099));
        assert!(retry_due(100, 1100));
    }

    /// From LarpCity #4950 5e618172, on the cell's clock function (2026-12-12, round 8).
    #[test]
    fn a_failed_make_is_retried_after_the_rest_and_a_made_one_is_kept() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let cell = AllocatorCell::new();
        let tries = AtomicUsize::new(0);
        let fail = || {
            tries.fetch_add(1, Ordering::Relaxed);
            None
        };
        assert!(cell.get_or_make(true, || 10, fail).is_none());
        assert_eq!(tries.load(Ordering::Relaxed), 1);
        // Still resting: no new try is made.
        assert!(cell.get_or_make(true, || 500, fail).is_none());
        assert_eq!(tries.load(Ordering::Relaxed), 1);
        // Rested: tried again, and this make succeeds and is kept.
        let made = || {
            tries.fetch_add(1, Ordering::Relaxed);
            Some(Allocator { raw: std::ptr::null_mut(), block: BLOCK })
        };
        assert!(cell.get_or_make(true, || 1010, made).is_some());
        assert_eq!(tries.load(Ordering::Relaxed), 2);
        assert!(cell.get_or_make(true, || 2000, fail).is_some());
        assert_eq!(tries.load(Ordering::Relaxed), 2);
        assert!(cell.get().is_some());
    }

    /// The forge's last review of #4950: a make that fails slowly is dated when it returns, so the
    /// next try still waits a whole rest after it (a clock that moves on during the make; ours,
    /// 2026-12-12, round 8).
    #[test]
    fn a_slow_failed_make_is_dated_when_it_returns() {
        use std::sync::atomic::{AtomicU64, Ordering};
        let cell = AllocatorCell::new();
        let clock = AtomicU64::new(10);
        let slow_fail = || {
            clock.store(1500, Ordering::Relaxed);
            None
        };
        assert!(cell.get_or_make(true, || clock.load(Ordering::Relaxed), slow_fail).is_none());
        assert!(!cell.may_make(true, 2499), "rests from 1500, not from 10");
        assert!(cell.may_make(true, 2500));
    }

    /// `CMAC_TEXHEAP_RETRY=0`: a failed make is final for the run, as the `OnceLock` had it
    /// (2026-12-12, round 8).
    #[test]
    fn without_retry_a_failed_make_is_final() {
        let cell = AllocatorCell::new();
        assert!(cell.may_make(false, 0));
        assert!(cell.get_or_make(false, || 10, || None).is_none());
        assert!(!cell.may_make(false, 1_000_000));
        let made = || Some(Allocator { raw: std::ptr::null_mut(), block: BLOCK });
        assert!(cell.get_or_make(false, || 1_000_000, made).is_none());
        assert!(cell.get().is_none());
    }

    /// `CMAC_TIGHT_ALIGNMENT` is off unless asked for (MiniXS f3e870a, where
    /// it is on unless `0`; 2026-12-10).
    #[test]
    fn tight_alignment_is_off_unless_asked_for() {
        assert!(!tight_alignment_asked(None));
        assert!(!tight_alignment_asked(Some("")));
        assert!(!tight_alignment_asked(Some("0")));
        assert!(!tight_alignment_asked(Some("off")));
        assert!(tight_alignment_asked(Some("1")));
        assert!(tight_alignment_asked(Some(" ON ")));
        assert!(tight_alignment_asked(Some("true")));
        assert!(tight_alignment_asked(Some("yes")));
    }

    /// Against a real card (ours, 2026-12-10; `cargo test -p cmac-gpu -- --ignored
    /// tight_alignment_places`): the same textures placed through two
    /// allocators, one with tight alignment asked for. Where the device has
    /// it, every texture is still placed, none takes more than without it,
    /// and those over 64 KiB that are no multiple of it take less. Where it
    /// has not, both allocators place alike.
    #[test]
    #[ignore = "requires a D3D12 hardware adapter"]
    fn tight_alignment_places_textures_in_no_more_than_the_default() {
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
        use windows::Win32::Graphics::Direct3D12::{
            D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_STATE_COMMON, D3D12CreateDevice, ID3D12Device,
        };
        use windows::Win32::Graphics::Dxgi::Common::{
            DXGI_FORMAT, DXGI_FORMAT_BC1_UNORM, DXGI_FORMAT_BC7_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC,
        };
        // SAFETY: a device of the default adapter and its DXGI adapter.
        let (device, adapter) = unsafe {
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device).unwrap();
            let device = device.unwrap();
            let adapter: IDXGIAdapter = CreateDXGIFactory2::<IDXGIFactory4>(DXGI_CREATE_FACTORY_FLAGS(0))
                .unwrap()
                .EnumAdapterByLuid(device.GetAdapterLuid())
                .unwrap();
            (device, adapter)
        };
        let make = |tight: bool| {
            let mut heaps = std::ptr::null_mut();
            // SAFETY: live device and adapter; the out pointer is ours.
            unsafe { cmac_d3d12ma_create(device.as_raw(), adapter.as_raw(), BLOCK, 1, tight.into(), 0, &mut heaps) }.ok().unwrap();
            heaps
        };
        let (plain, tight) = (make(false), make(true));
        // SAFETY: allocators made above.
        let (has, has_plain) = unsafe { (cmac_d3d12ma_tight(tight) != 0, cmac_d3d12ma_tight(plain) != 0) };
        assert!(!has_plain, "not asked for, not in use");
        let texture = |width: u64, height: u32, mips: u16, format: DXGI_FORMAT| D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: width,
            Height: height,
            DepthOrArraySize: 1,
            MipLevels: mips,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            ..Default::default()
        };
        let place = |heaps: *mut c_void, desc: &D3D12_RESOURCE_DESC| {
            let mut raw = std::ptr::null_mut();
            let (mut bytes, mut how, mut saved) = (0u64, 0u32, 0u64);
            // SAFETY: live allocator and device; a whole description; out pointers of ours.
            let made = unsafe {
                cmac_d3d12ma_texture(
                    heaps,
                    device.as_raw(),
                    desc,
                    D3D12_RESOURCE_STATE_COMMON.0,
                    1,
                    &mut raw,
                    &mut bytes,
                    &mut how,
                    &mut saved,
                    std::ptr::null(),
                )
            };
            assert!(made.is_ok() && !raw.is_null(), "placed: {made:?}");
            // SAFETY: a reference the call gave us; dropped at the end of the test.
            (unsafe { ID3D12Resource::from_raw(raw) }, bytes, how, saved)
        };
        let descs = [
            texture(64, 64, 7, DXGI_FORMAT_BC7_UNORM),
            texture(300, 300, 1, DXGI_FORMAT_R8G8B8A8_UNORM),
            texture(512, 512, 10, DXGI_FORMAT_BC7_UNORM),
            texture(1024, 1024, 11, DXGI_FORMAT_BC1_UNORM),
            texture(2048, 2048, 12, DXGI_FORMAT_BC7_UNORM),
        ];
        let mut kept = Vec::new();
        let mut less = 0;
        for desc in &descs {
            let (a, plain_bytes, plain_how, _) = place(plain, desc);
            let (b, tight_bytes, tight_how, saved) = place(tight, desc);
            println!(
                "{}x{} {} levels: {plain_bytes} bytes (how {plain_how}) plain, {tight_bytes} bytes (how {tight_how}, saved \
                 {saved}) with tight alignment asked for (in use: {has})",
                desc.Width, desc.Height, desc.MipLevels
            );
            assert!(tight_bytes <= plain_bytes, "never more than without it");
            if !has {
                assert_eq!((tight_bytes, tight_how), (plain_bytes, plain_how), "not there: placed alike");
            }
            less += usize::from(tight_bytes < plain_bytes);
            kept.push((a, b));
        }
        if has {
            assert!(less > 0, "the device has tight alignment and no texture took less");
        }
    }
}

/// The allocator's search of one heap (`BlockMetadata_TLSF::CreateAllocationRequest`), on virtual
/// blocks: no device. From LarpCity (larpcity/larp, GPL-3.0) #3700 1b7272e6, by popgirl993
/// (2026-12-12, round 8), with `CMAC_TLSF_FAST_FAIL` off checked against on where the answers must
/// be the same.
#[cfg(test)]
mod search_tests {
    use std::ffi::c_void;
    use std::sync::{Mutex, MutexGuard};
    use std::time::{Duration, Instant};

    unsafe extern "C" {
        fn cmac_d3d12ma_test_heap(pieces: u32, piece: u64) -> *mut c_void;
        fn cmac_d3d12ma_test_ask(heap: *mut c_void, bytes: u64, align: u64, rounds: u32) -> u32;
        fn cmac_d3d12ma_test_heap_of(sizes: *const u64, count: u32, holes: u32) -> *mut c_void;
        fn cmac_d3d12ma_test_place(heap: *mut c_void, bytes: u64, align: u64, flags: u32) -> u64;
        fn cmac_d3d12ma_test_heap_free(heap: *mut c_void);
    }

    /// `ALLOCATION_FLAG_STRATEGY_MIN_MEMORY` and `_MIN_TIME`.
    const MIN_MEMORY: u32 = 0x0001_0000;
    const MIN_TIME: u32 = 0x0002_0000;

    const PIECE: u64 = 64 << 10;

    /// The switch is one atomic of the shim's for the process: the tests that set it, and the
    /// timing test that needs it on, take turns (ours, 2026-12-12).
    static SWITCH: Mutex<()> = Mutex::new(());

    /// The switch held at `on` until the guard goes; on again after.
    struct FastFail {
        _turn: MutexGuard<'static, ()>,
    }

    impl FastFail {
        fn set(on: bool) -> Self {
            let guard = SWITCH.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            // SAFETY: a store to one atomic of the shim's.
            unsafe { super::cmac_d3d12ma_set_tlsf_fast_fail(on.into()) };
            Self { _turn: guard }
        }
    }

    impl Drop for FastFail {
        fn drop(&mut self) {
            // SAFETY: as in `set`.
            unsafe { super::cmac_d3d12ma_set_tlsf_fast_fail(1) };
        }
    }

    /// A heap of `pieces` 64 KiB pieces with every other one free.
    struct Fragmented(*mut c_void);

    impl Fragmented {
        fn new(pieces: u32) -> Self {
            // SAFETY: a plain function of the shim's; no device is used.
            let heap = unsafe { cmac_d3d12ma_test_heap(pieces, PIECE) };
            assert!(!heap.is_null());
            Self(heap)
        }

        /// How many of `rounds` requests for `bytes` the heap refuses.
        fn refused(&self, bytes: u64, rounds: u32) -> u32 {
            // SAFETY: the heap is live until drop.
            unsafe { cmac_d3d12ma_test_ask(self.0, bytes, PIECE, rounds) }
        }

        /// What one refusal of two pieces' bytes takes: the least of
        /// several timed runs.
        fn refusal(&self, rounds: u32) -> Duration {
            let run = || {
                let from = Instant::now();
                assert_eq!(self.refused(2 * PIECE, rounds), rounds);
                from.elapsed() / rounds
            };
            (0..7).map(|_| run()).min().unwrap()
        }
    }

    impl Drop for Fragmented {
        fn drop(&mut self) {
            // SAFETY: made by `new`, freed once.
            unsafe { cmac_d3d12ma_test_heap_free(self.0) }
        }
    }

    #[test]
    fn a_fragmented_heap_places_what_fits_and_refuses_what_does_not() {
        for on in [true, false] {
            let _switch = FastFail::set(on);
            let heap = Fragmented::new(1024);
            assert_eq!(heap.refused(PIECE / 4, 64), 0, "fast fail {on}");
            assert_eq!(heap.refused(PIECE, 64), 0, "fast fail {on}");
            assert_eq!(heap.refused(PIECE + 1, 64), 64, "fast fail {on}");
            assert_eq!(heap.refused(2 * PIECE, 64), 64, "fast fail {on}");
            assert_eq!(heap.refused(PIECE, 64), 0, "a refusal leaves the heap as it was (fast fail {on})");
        }
    }

    /// The search still goes on to the lists of larger pieces when the
    /// first one it finds does not fit: a 96 KiB hole at 64 KiB cannot
    /// hold 64 KiB on 256 KiB, the 128 KiB hole at 256 KiB can, and it is
    /// in a later list. The same answers with the switch off (ours).
    #[test]
    fn a_piece_in_a_later_list_is_found_when_the_first_fails_alignment() {
        const K: u64 = 1 << 10;
        let sizes = [64 * K, 96 * K, 96 * K, 128 * K, 128 * K];
        for on in [true, false] {
            let _switch = FastFail::set(on);
            // SAFETY: plain functions of the shim's; no device is used.
            let heap = Fragmented(unsafe { cmac_d3d12ma_test_heap_of(sizes.as_ptr(), 5, 0b01010) });
            assert!(!heap.0.is_null());
            // SAFETY: the heap is live until drop.
            let place = |bytes, align, flags| unsafe { cmac_d3d12ma_test_place(heap.0, bytes, align, flags) };
            assert_eq!(place(96 * K, 1, MIN_MEMORY), 64 * K, "the first hole is where the test means it to be");
            assert_eq!(place(128 * K, 1, MIN_MEMORY), 256 * K, "and the second");
            for (flags, name) in [(0, "default"), (MIN_TIME, "MIN_TIME"), (MIN_MEMORY, "MIN_MEMORY")] {
                assert_eq!(place(64 * K, 256 * K, flags), 256 * K, "{name}, fast fail {on}");
            }
            assert_eq!(place(64 * K, 512 * K, 0), u64::MAX, "no hole starts on 512 KiB (fast fail {on})");
        }
    }

    /// The search gives the same answers as the released file's, so
    /// only its cost can be told apart: it must not walk every free
    /// piece of a heap to refuse. The assertion is on the ratio of two
    /// times measured here, each the least of seven runs: about 1 with the
    /// switch on, about 300 with the released search (113 us against
    /// 0.36 us in the source's run).
    #[test]
    fn a_refusal_does_not_walk_the_free_pieces() {
        let _switch = FastFail::set(true);
        let (few, many) = (Fragmented::new(16), Fragmented::new(64 << 10));
        let (few, many) = (few.refusal(20_000), many.refusal(200));
        println!("a refusal by a heap of 8 free pieces {few:?}, of 32,768 free pieces {many:?}");
        assert!(many < few * 32, "8 free pieces {few:?}, 32,768 free pieces {many:?}");
    }
}
