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
//! `LARP_TEX_POOLS` (default on) the textures that are no targets are split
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
    // (`segregated`: the size-segregated pools, `LARP_TEX_POOLS`; vodka ed07de8, 2026-12-10.)
    fn larp_d3d12ma_create(
        device: *mut c_void,
        adapter: *mut c_void,
        block: u64,
        segregated: i32,
        heaps: *mut *mut c_void,
    ) -> HRESULT;
    fn larp_d3d12ma_texture(
        heaps: *mut c_void,
        device: *mut c_void,
        desc: *const D3D12_RESOURCE_DESC,
        state: i32,
        grow: i32,
        texture: *mut *mut c_void,
        bytes: *mut u64,
        how: *mut u32,
        saved: *mut u64,
    ) -> HRESULT;
    fn larp_d3d12ma_bytes(heaps: *mut c_void, all: *mut u64, taken: *mut u64);
    fn larp_d3d12ma_blocks(heaps: *mut c_void, count: *mut u64, bytes: *mut u64);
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
/// texture left, and lets a heap empty twice as soon (upstream larp #5690).
/// Vodka (skuza-oss/vodka, GPL-3.0-or-later) ed07de8 came to the same size
/// for its "8 GB VRAM size-segregated heaps" on a card whose budget is under
/// 10 GiB (`crate::cardmem::tight_budget`). No texture is placed coarser for
/// it. (Merged 2026-12-10: upstream's card-size test and vodka's budget test
/// both choose it.)
pub(crate) const SMALL_CARD_BLOCK: u64 = 32 << 20;
/// Cards under this have heaps of [`SMALL_CARD_BLOCK`].
const SMALL_CARD: u64 = 10 << 30;

/// The heap size for a card of `dedicated` bytes of its own memory (0:
/// unknown, the default) (upstream larp #5690).
pub(crate) fn block_for(dedicated: u64) -> u64 {
    if dedicated != 0 && dedicated < SMALL_CARD { SMALL_CARD_BLOCK } else { BLOCK }
}

/// `LARP_TEX_POOLS` (default on): the textures that are no targets are
/// placed in pools of their own by size, best fit (`d3d12ma/shim.cpp`); `0`
/// or `off`: the three pools of one heap size, as before. From vodka
/// (skuza-oss/vodka, GPL-3.0-or-later) ed07de8, ported 2026-12-10.
fn segregated() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::perf_flags::env_bool(&ON, "LARP_TEX_POOLS", "placed textures in size-segregated heap pools")
}

/// The largest heap of the pools: `LARP_TEX_BLOCK_MB` where that is a number
/// of MB from 8 to 256, else [`SMALL_CARD_BLOCK`] on a card of under 10 GiB
/// of its own memory (`dedicated`, upstream larp #5690's [`block_for`]) or,
/// with the size-segregated pools, a budget under 10 GiB (`tight_budget`,
/// vodka's test), else [`BLOCK`]. From vodka (skuza-oss/vodka,
/// GPL-3.0-or-later) ed07de8 (`select_block_size`), ported 2026-12-10, with
/// upstream's card-size test added in the merge the same day: the card's own
/// memory is known when the allocator is made, where the budget may not be
/// yet.
fn block_size(asked_mb: Option<&str>, segregated: bool, tight_budget: bool, dedicated: u64) -> u64 {
    if let Some(mb) = asked_mb.and_then(|v| v.trim().parse::<u64>().ok()).filter(|mb| (8..=256).contains(mb)) {
        return mb << 20;
    }
    if block_for(dedicated) == SMALL_CARD_BLOCK || (segregated && tight_budget) { SMALL_CARD_BLOCK } else { BLOCK }
}

/// The largest heap size of the pools, for the budget's line
/// (`crate::cardmem`); [`BLOCK`] before the first texture. (vodka ed07de8,
/// 2026-12-10: the size is chosen at the first texture now.)
pub(crate) fn block() -> u64 {
    ALLOCATOR.get().and_then(Option::as_ref).map_or(BLOCK, |a| a.block)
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

static ALLOCATOR: OnceLock<Option<Allocator>> = OnceLock::new();

fn allocator(host: &crate::host::Host) -> Option<&'static Allocator> {
    if let Some(a) = ALLOCATOR.get() {
        return a.as_ref();
    }
    // The heap size and the card's budget are asked before the allocator is
    // made, not inside its making: the budget's look asks this module for
    // its heaps' bytes (`crate::cardmem` `look`). (vodka ed07de8, 2026-12-10.)
    let segregated = segregated();
    let asked_mb = std::env::var("LARP_TEX_BLOCK_MB").ok();
    let tight = segregated && crate::cardmem::tight_budget();
    ALLOCATOR
        .get_or_init(|| {
            // SAFETY: plain queries and object creation; the allocator
            // holds the device and the adapter it is given.
            let made = unsafe {
                (|| -> windows::core::Result<Allocator> {
                    let adapter: IDXGIAdapter = CreateDXGIFactory2::<IDXGIFactory4>(DXGI_CREATE_FACTORY_FLAGS(0))?
                        .EnumAdapterByLuid(host.device.GetAdapterLuid())?;
                    // The card's own memory (upstream larp #5690), with vodka's
                    // budget test and size override ([`block_size`], merged
                    // 2026-12-10).
                    let dedicated = adapter.GetDesc().map_or(0, |d| d.DedicatedVideoMemory as u64);
                    let block = block_size(asked_mb.as_deref(), segregated, tight, dedicated);
                    let mut allocator = std::ptr::null_mut();
                    larp_d3d12ma_create(
                        host.device.as_raw(),
                        adapter.as_raw(),
                        block,
                        segregated.into(),
                        &mut allocator,
                    )
                    .ok()?;
                    Ok(Allocator { raw: allocator, block })
                })()
            };
            match made {
                Ok(allocator) => {
                    tracing::info!(
                        "placed textures: host textures cut from D3D12 Memory Allocator's heaps of {} MB at most in \
                         the layer's pools{}, a heap made while the card's budget allows",
                        allocator.block >> 20,
                        if segregated { ", by size (LARP_TEX_POOLS)" } else { "" }
                    );
                    Some(allocator)
                }
                Err(e) => {
                    tracing::error!(error = %e, "placed textures: no allocator for their host textures: none is made");
                    None
                }
            }
        })
        .as_ref()
}

/// A host texture of `desc` (the host's layout) in `state`, placed in a
/// piece of a heap of the allocator's (module comment: whether one may be
/// made for it). `None`, said once, if the allocator or the host refuses
/// it.
#[track_caller]
pub(crate) fn texture(
    host: &crate::host::Host,
    desc: *const D3D12_RESOURCE_DESC,
    state: D3D12_RESOURCE_STATES,
) -> Option<ID3D12Resource> {
    let allocator = allocator(host)?;
    let mut texture = std::ptr::null_mut();
    let (mut bytes, mut how, mut saved) = (0u64, 0u32, 0u64);
    // (The allocator's largest heap: vodka ed07de8, 2026-12-10.)
    let grow = crate::cardmem::may_grow(allocator.block);
    // SAFETY: the allocator and the device are live; `desc` is a whole
    // description the caller holds; the out pointers are ours.
    let made = unsafe {
        larp_d3d12ma_texture(
            allocator.raw,
            host.device.as_raw(),
            desc,
            state.0,
            grow.into(),
            &mut texture,
            &mut bytes,
            &mut how,
            &mut saved,
        )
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
    // SAFETY: a reference the call gave us.
    Some(unsafe { ID3D12Resource::from_raw(texture) })
}

/// The bytes of the heaps on the card and, of them, those in pieces taken
/// (the allocator's own counts); `None` before the first texture. A piece
/// given back is free space of its heap, for the next texture: the heap
/// itself goes back to the system only when it is empty, so letting
/// textures go lowers the second figure and, as a rule, not the card's
/// memory in use.
pub(crate) fn bytes() -> Option<[u64; 2]> {
    let allocator = ALLOCATOR.get()?.as_ref()?;
    let (mut heaps, mut taken) = (0u64, 0u64);
    // SAFETY: the allocator is live for the run; the out pointers are ours.
    unsafe { larp_d3d12ma_bytes(allocator.raw, &mut heaps, &mut taken) };
    Some([heaps, taken])
}

/// The pools' heaps, their count and bytes, and the bytes of all the
/// allocator's heaps (the rest are heaps of one texture); `None` before
/// the first texture. A pass over the heaps: for a line, not a frame.
pub(crate) fn blocks() -> Option<[u64; 3]> {
    let allocator = ALLOCATOR.get()?.as_ref()?;
    let (mut count, mut pooled, mut all, mut taken) = (0u64, 0u64, 0u64, 0u64);
    // SAFETY: the allocator is live for the run; the out pointers are ours.
    unsafe {
        larp_d3d12ma_blocks(allocator.raw, &mut count, &mut pooled);
        larp_d3d12ma_bytes(allocator.raw, &mut all, &mut taken);
    }
    Some([count, pooled, all])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Upstream larp #5690 (taken 2026-12-10).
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
        assert_eq!(block_size(None, true, true, BIG), SMALL_CARD_BLOCK);
        assert_eq!(block_size(None, true, false, BIG), BLOCK);
        assert_eq!(block_size(Some(" 8 "), true, false, BIG), 8 << 20);
        assert_eq!(block_size(Some("256"), true, true, BIG), 256 << 20);
        assert_eq!(block_size(Some("7"), true, true, BIG), SMALL_CARD_BLOCK);
        assert_eq!(block_size(Some("257"), true, false, BIG), BLOCK);
        // Without the pools, the budget test does not pick the size; a card's
        // own memory under 10 GiB still does (upstream #5690).
        assert_eq!(block_size(None, false, true, BIG), BLOCK);
        assert_eq!(block_size(None, false, false, 8 << 30), SMALL_CARD_BLOCK);
        assert_eq!(block_size(Some("16"), false, true, 8 << 30), 16 << 20);
        // An unknown card size (0) leaves it to the budget test.
        assert_eq!(block_size(None, true, false, 0), BLOCK);
    }
}
