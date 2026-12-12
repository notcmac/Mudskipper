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
    ) -> HRESULT;
    fn cmac_d3d12ma_bytes(heaps: *mut c_void, all: *mut u64, taken: *mut u64);
    fn cmac_d3d12ma_blocks(heaps: *mut c_void, count: *mut u64, bytes: *mut u64);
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
    let asked_mb = std::env::var("CMAC_TEX_BLOCK_MB").ok();
    let tight = segregated && crate::cardmem::tight_budget();
    // Room for the larger heaps, asked here too, outside the allocator's
    // making (vodka 88d765f, 2026-12-11).
    let roomy = streaming_blocks_on() && streaming_room(crate::cardmem::figures());
    // (MiniXS f3e870a, 2026-12-10.)
    let tight_alignment = tight_alignment_asked(std::env::var("CMAC_TIGHT_ALIGNMENT").ok().as_deref());
    ALLOCATOR
        .get_or_init(|| {
            // SAFETY: plain queries and object creation; the allocator
            // holds the device and the adapter it is given.
            let made = unsafe {
                (|| -> windows::core::Result<Allocator> {
                    let adapter: IDXGIAdapter = CreateDXGIFactory2::<IDXGIFactory4>(DXGI_CREATE_FACTORY_FLAGS(0))?
                        .EnumAdapterByLuid(host.device.GetAdapterLuid())?;
                    // The card's own memory (upstream LarpCity #5690), with vodka's
                    // budget test and size override ([`block_size`], merged
                    // 2026-12-10).
                    let dedicated = adapter.GetDesc().map_or(0, |d| d.DedicatedVideoMemory as u64);
                    // (`roomy`: vodka 88d765f's larger heaps, 2026-12-11.)
                    let block = block_size(asked_mb.as_deref(), segregated, tight, dedicated, roomy);
                    let mut allocator = std::ptr::null_mut();
                    cmac_d3d12ma_create(
                        host.device.as_raw(),
                        adapter.as_raw(),
                        block,
                        segregated.into(),
                        tight_alignment.into(),
                        &mut allocator,
                    )
                    .ok()?;
                    // Asked for: whether the device has it is said either way (MiniXS f3e870a, 2026-12-10).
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
    unsafe { cmac_d3d12ma_bytes(allocator.raw, &mut heaps, &mut taken) };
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
        cmac_d3d12ma_blocks(allocator.raw, &mut count, &mut pooled);
        cmac_d3d12ma_bytes(allocator.raw, &mut all, &mut taken);
    }
    Some([count, pooled, all])
}

#[cfg(test)]
mod tests {
    use super::*;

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
            unsafe { cmac_d3d12ma_create(device.as_raw(), adapter.as_raw(), BLOCK, 1, tight.into(), &mut heaps) }.ok().unwrap();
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
