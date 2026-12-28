//! WDDM video-memory residency priorities (`ID3D12Device1::SetResidencyPriority`).
//!
//! **As Windows ranks them** (`CMAC_RESIDENCY_AS_WINDOWS`, [`as_windows`], on by default since 2026-12-25).
//! Microsoft's "Residency" page: what is made with the flags of a render target, a depth buffer or unordered
//! access gets `HIGH` plus its size in steps of 10 MB, all else `NORMAL`; on a full card the lower ones leave
//! first. The tiers below were made in the belief that everything starts at `NORMAL`, so they put
//! shader-written textures and buffers at `0x9000_0000`, below what Windows gives them, and took the size
//! part off the targets: on a full card those could be moved to the PC's memory before colder things. So a
//! committed resource with one of those flags is left alone ([`set_resource`]), a heap that holds what a frame
//! writes counts its size as Windows does, and the slabs of small copies go last ([`Priority::Last`]). From
//! Darner `5cc16033`, `67f13888`, `f53993eb` (GPL-3.0-or-later).
//!
//! **The tiers** (all of it with `CMAC_RESIDENCY_AS_WINDOWS=0`).
//! By default every D3D12 heap and committed resource receives
//! `D3D12_RESIDENCY_PRIORITY_NORMAL`. On 6–12 GiB GPUs under memory pressure,
//! WDDM's video memory manager (`VidMm`) treats render targets, depth-stencil
//! buffers, frame-generation surfaces, and GPU work heaps the same as cold
//! streamed textures or system-memory staging buffers, causing eviction stalls
//! when hot frame resources are paged out across PCIe.
//!
//! This module assigns a four-tier priority hierarchy strictly within D3D12's
//! guaranteed non-privileged range (`LOW`..=`HIGH`; `MAXIMUM` is avoided per
//! Microsoft's D3D12 guidance because it is not guaranteed on all systems):
//!
//! - [`Priority::Critical`] (`D3D12_RESIDENCY_PRIORITY_HIGH`, `0xA001_0000`):
//!   committed render targets, depth-stencil textures and depth twins, frame
//!   generation and sharpening surfaces, and card-local buffer heaps (`heaps::Kind::Card`).
//! - [`Priority::Elevated`] (`0x9000_0000`, midpoint between `NORMAL` and `HIGH`):
//!   committed unordered-access textures, shader-writable card buffers, and
//!   CPU-visible VRAM (`GPU_UPLOAD` / NVAPI CVV) allocations.
//! - *(Untouched WDDM default `NORMAL`, `0x7800_0000`)*: read-only streamed and
//!   sampled textures, so WDDM trims cold streamed textures before hot targets.
//! - [`Priority::Low`] (`D3D12_RESIDENCY_PRIORITY_LOW`, `0x5000_0000`):
//!   system-memory upload, read-back, and shared staging heaps/buffers.
//!
//! Note: D3D12 requires `SetResidencyPriority` to be called on committed
//! resources or on the owning `ID3D12Heap` (never on placed resources).
//!
//! Enabled by default; set `CMAC_RESIDENCY_PRIORITY=0` (or `off`/`false`/`no`)
//! to disable for A/B testing.
//!
//! With `CMAC_AMD_RESIDENCY_SKIP` on an AMD card (sc-streaming-28, off by default) the host
//! device's `ID3D12Device1` is cast once and kept (`crate::amd_speed::texture_upload`); off, and on
//! every other card, every call casts as before. The priorities themselves do not change.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use windows::Win32::Foundation::{E_NOINTERFACE, E_NOTIMPL};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_RESIDENCY_PRIORITY, D3D12_RESIDENCY_PRIORITY_HIGH, D3D12_RESIDENCY_PRIORITY_LOW,
    ID3D12Device, ID3D12Device1, ID3D12Heap, ID3D12Pageable, ID3D12Resource,
};
use windows::core::Interface;

/// Midpoint between `D3D12_RESIDENCY_PRIORITY_NORMAL` (`0x7800_0000`) and
/// `D3D12_RESIDENCY_PRIORITY_HIGH` (`0xA001_0000`).
const PRIORITY_ELEVATED: D3D12_RESIDENCY_PRIORITY = D3D12_RESIDENCY_PRIORITY(0x9000_0000_u32 as i32);

/// Residency tier for a committed resource or `ID3D12Heap`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Priority {
    /// The slabs of small copies of memory the GPU owns, which many programs read all through a frame:
    /// over every target ([`as_windows`]).
    Last,
    /// Render targets, depth-stencil buffers, frame-gen/sharpening surfaces,
    /// and card-local buffer heaps (`D3D12_RESIDENCY_PRIORITY_HIGH`).
    Critical,
    /// Shader-writable UAV textures, card UAV buffers, and CPU-visible VRAM
    /// buffers (strictly above WDDM `NORMAL`, below `Critical`).
    Elevated,
    /// System-memory upload, read-back, and shared staging allocations
    /// (`D3D12_RESIDENCY_PRIORITY_LOW`).
    Low,
}

impl Priority {
    #[inline]
    pub(crate) const fn raw(self) -> D3D12_RESIDENCY_PRIORITY {
        match self {
            Self::Last => D3D12_RESIDENCY_PRIORITY(D3D12_RESIDENCY_PRIORITY_HIGH.0 | 0xFFFF),
            Self::Critical => D3D12_RESIDENCY_PRIORITY_HIGH,
            Self::Elevated => PRIORITY_ELEVATED,
            Self::Low => D3D12_RESIDENCY_PRIORITY_LOW,
        }
    }

    /// [`Priority::raw`] of a heap of `bytes`: with `windows`, [`Priority::Critical`] has the size in steps of
    /// 10 MB in its low 16 bits, as Windows' own default has it.
    const fn raw_of_heap(self, bytes: u64, windows: bool) -> D3D12_RESIDENCY_PRIORITY {
        let raw = self.raw();
        match self {
            Self::Critical if windows => {
                let steps = bytes / 10_000_000;
                D3D12_RESIDENCY_PRIORITY(raw.0 | if steps > 0xFFFF { 0xFFFF } else { steps as i32 })
            }
            _ => raw,
        }
    }

    #[inline]
    const fn bucket(self) -> usize {
        match self {
            Self::Last | Self::Critical => 0,
            Self::Elevated => 1,
            Self::Low => 2,
        }
    }
}

/// Applied residency priority calls by tier (`[Critical, Elevated, Low]`) plus failures.
static COUNTS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// Cleared once if the runtime reports `ID3D12Device1` / `SetResidencyPriority` unsupported.
static SUPPORTED: AtomicBool = AtomicBool::new(true);

fn flag_on(value: Option<&std::ffi::OsStr>) -> bool {
    value
        .and_then(|v| v.to_str())
        .map(str::trim)
        .is_none_or(|v| {
            v != "0"
                && !v.eq_ignore_ascii_case("off")
                && !v.eq_ignore_ascii_case("false")
                && !v.eq_ignore_ascii_case("no")
        })
}

/// Whether WDDM residency priority tagging is active (`CMAC_RESIDENCY_PRIORITY`, default on).
#[inline]
pub(crate) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = flag_on(std::env::var_os("CMAC_RESIDENCY_PRIORITY").as_deref());
        tracing::info!(on, "residency: WDDM tiered residency priorities (CMAC_RESIDENCY_PRIORITY)");
        on
    })
}

/// `CMAC_RESIDENCY_AS_WINDOWS` (on unless `0`, `off`, `false` or `no`): what the frame writes is never ranked
/// below what Windows itself gives it (module comment). Its effect is on a card whose memory is full only.
pub(crate) fn as_windows() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = flag_on(std::env::var_os("CMAC_RESIDENCY_AS_WINDOWS").as_deref());
        tracing::info!(on, "residency: targets and written memory keep at least Windows' own priority (CMAC_RESIDENCY_AS_WINDOWS)");
        on
    })
}

/// The tier of a heap of buffers that shaders write (committed ones Windows ranks highest).
pub(crate) fn written_heap() -> Priority {
    if as_windows() { Priority::Critical } else { Priority::Elevated }
}

/// The tier of the slabs of small copies of memory the GPU owns (`crate::ownedslab`).
pub(crate) fn copies_heap() -> Priority {
    if as_windows() { Priority::Last } else { Priority::Elevated }
}

/// Whether Windows gives a resource of `flags` its highest default: made as a render target, a depth buffer or
/// for unordered access.
const fn windows_high(flags: u32) -> bool {
    flags & 7 != 0
}

/// Whether the shared alias pool's heaps (`crate::poolheap`, cards with a
/// budget under 10 GiB) are tagged [`Priority::Critical`], as the committed
/// render targets and depth buffers they stand for are
/// (`CMAC_RESIDENCY_ALIAS_POOL`, default on, `0` turns it off; needs
/// `CMAC_RESIDENCY_PRIORITY` on).
///
/// Left at the default priority, that heap (about 0.5 GiB of every pass's
/// targets) ranks under the card buffer heaps and is what the system moves
/// to the PC's memory when a new heap needs room: a kernel trace of a run
/// on a card of 8 GB (issue #3789) shows a 512 MiB heap of aliased placed
/// resources at the default class moved off the card for two new 128 MiB
/// heaps of the high class, 22 failed moves back, and the wait for the card
/// at 90 to 128 ms a frame from then on. On by default since a run on a
/// card of 8 GB (issue #4650) compared the two: without it 25.9 fps fell to
/// 7.7 with the wait for the card at 98 ms, with it 26.5 fps fell only to
/// 18 to 20 with the wait at 3 to 15 ms.
pub(crate) fn alias_pool() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = enabled() && flag_on(std::env::var_os("CMAC_RESIDENCY_ALIAS_POOL").as_deref());
        tracing::info!(on, "residency: the shared alias pool's heaps at the render targets' priority (CMAC_RESIDENCY_ALIAS_POOL)");
        on
    })
}



/// `CMAC_RESIDENCY_PLACED_HEAPS` (on unless `0`, `off`, `false` or `no` since 2026-12-12 evening; needs
/// `CMAC_RESIDENCY_PRIORITY` on): the last heaps left at WDDM's default priority that hold what a
/// frame draws into or writes are tagged as their committed kind is: the texture heaps' pool of
/// render targets and depth buffers and a target's heap of its own (`d3d12ma/shim.cpp`,
/// `crate::texheap`) at [`Priority::Critical`], and the slabs of host copies of memory the GPU owns
/// (`crate::ownedslab`) at [`Priority::Elevated`], as the committed shader-writable buffers are.
/// Streamed textures stay at the default, so under pressure the system moves those out first.
///
/// From LarpCity (larpcity/larp, GPL-3.0) #3288 cfd3e7c4, by AndyRCC (2026-12-12, round 8); its
/// alias-pool part is here already (`CMAC_RESIDENCY_ALIAS_POOL`). Off at first: open upstream with the
/// review's evidence split, an 8 GB card's paging stalls of over 1 GB past its budget gone with the
/// tiers on, a 6 GB card slower with them (18.4 against 21.6 fps on average). On by default
/// since 2026-12-12 evening, the user: (words left out), for the 8 to 12 GB cards the to-do list names, read as this module's other switches
/// ([`flag_on`]); it read `1`, `on`, `true` or `yes` only before.
pub(crate) fn placed_heaps() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = enabled() && flag_on(std::env::var_os("CMAC_RESIDENCY_PLACED_HEAPS").as_deref());
        tracing::info!(
            on,
            "residency: the placed target texture heaps and the owned-copy slabs at their committed kind's priority \
             (CMAC_RESIDENCY_PLACED_HEAPS)"
        );
        on
    })
}

/// Classifies a committed texture's `D3D12_RESOURCE_FLAGS` bitmask into a
/// residency tier, or `None` to leave read-only/streamed textures at WDDM's
/// default `NORMAL` priority.
///
/// Bit definitions match `D3D12_RESOURCE_FLAGS`:
/// `0x1` = `ALLOW_RENDER_TARGET`, `0x2` = `ALLOW_DEPTH_STENCIL`,
/// `0x4` = `ALLOW_UNORDERED_ACCESS`.
///
/// With `windows` ([`as_windows`]) one only shaders write ranks with the targets, as Windows has it.
#[inline]
pub(crate) const fn for_texture_flags(flags: u32, windows: bool) -> Option<Priority> {
    const ALLOW_RENDER_TARGET: u32 = 1;
    const ALLOW_DEPTH_STENCIL: u32 = 2;
    const ALLOW_UNORDERED_ACCESS: u32 = 4;
    if flags & (ALLOW_RENDER_TARGET | ALLOW_DEPTH_STENCIL) != 0 {
        Some(Priority::Critical)
    } else if flags & ALLOW_UNORDERED_ACCESS != 0 {
        Some(if windows { Priority::Critical } else { Priority::Elevated })
    } else {
        None
    }
}

/// Sets the WDDM residency priority of a **committed** `ID3D12Resource`, unless Windows' own is at least as
/// high ([`as_windows`], [`windows_high`]).
///
/// Must not be called on placed resources (call [`set_heap`] on their owning
/// `ID3D12Heap` instead).
pub(crate) fn set_resource(device: &ID3D12Device, resource: &ID3D12Resource, priority: Priority) {
    if !enabled() || !SUPPORTED.load(Ordering::Relaxed) {
        return;
    }
    // SAFETY: a live resource.
    if priority != Priority::Low && as_windows() && windows_high(unsafe { resource.GetDesc() }.Flags.0 as u32) {
        return;
    }
    if let Ok(pageable) = resource.cast::<ID3D12Pageable>() {
        set_pageable(device, &pageable, priority, priority.raw());
    }
}

/// Sets the WDDM residency priority of an `ID3D12Heap` (covering all resources
/// placed inside it).
pub(crate) fn set_heap(device: &ID3D12Device, heap: &ID3D12Heap, priority: Priority) {
    if !enabled() || !SUPPORTED.load(Ordering::Relaxed) {
        return;
    }
    if let Ok(pageable) = heap.cast::<ID3D12Pageable>() {
        // SAFETY: a live heap.
        let bytes = unsafe { heap.GetDesc() }.SizeInBytes;
        set_pageable(device, &pageable, priority, priority.raw_of_heap(bytes, as_windows()));
    }
}

/// sc-streaming-28 (`CMAC_AMD_RESIDENCY_SKIP`, AMD cards only, off by default): the first device's
/// `ID3D12Device1`, kept with that device's address. Written only with the switch on.
static DEVICE1: OnceLock<(usize, ID3D12Device1)> = OnceLock::new();

/// The kept `ID3D12Device1` for `device` (cast and kept on the first call); `None` for another
/// device than the kept one, or where the cast fails (the caller then casts as before).
fn kept_device1<'a>(kept: &'a OnceLock<(usize, ID3D12Device1)>, device: &ID3D12Device) -> Option<&'a ID3D12Device1> {
    let at = device.as_raw() as usize;
    let (kept_at, device1) = match kept.get() {
        Some(k) if k.0 == at => {
            crate::amd_speed::texture_upload::residency_cast_saved();
            return Some(&k.1);
        }
        Some(k) => k,
        None => {
            let device1 = device.cast::<ID3D12Device1>().ok()?;
            kept.get_or_init(|| (at, device1))
        }
    };
    (*kept_at == at).then_some(device1)
}

/// `priority` is the tier (counted); `raw` the value set, which for a heap may have its size added
/// ([`Priority::raw_of_heap`]).
fn set_pageable(device: &ID3D12Device, pageable: &ID3D12Pageable, priority: Priority, raw: D3D12_RESIDENCY_PRIORITY) {
    if crate::amd_speed::texture_upload::RESIDENCY_SKIP.on()
        && let Some(device1) = kept_device1(&DEVICE1, device)
    {
        set_pageable_on(device1, pageable, priority, raw);
        return;
    }
    let Ok(device1) = device.cast::<ID3D12Device1>() else {
        if SUPPORTED.swap(false, Ordering::Relaxed) {
            tracing::info!("residency: ID3D12Device1 unavailable; leaving default residency priorities");
        }
        return;
    };
    set_pageable_on(&device1, pageable, priority, raw);
}

fn set_pageable_on(device1: &ID3D12Device1, pageable: &ID3D12Pageable, priority: Priority, raw: D3D12_RESIDENCY_PRIORITY) {
    let objects = [Some(pageable.clone())];
    let priorities = [raw];
    let began = crate::amd_speed::texture_upload::residency_begin();
    // SAFETY: `objects` and `priorities` are valid 1-element arrays backed by a live pageable.
    let result = unsafe { device1.SetResidencyPriority(1, objects.as_ptr(), priorities.as_ptr()) };
    crate::amd_speed::texture_upload::residency_done(began, result.is_ok());
    match result {
        Ok(()) => {
            COUNTS[priority.bucket()].fetch_add(1, Ordering::Relaxed);
        }
        Err(e) if e.code() == E_NOTIMPL || e.code() == E_NOINTERFACE => {
            if SUPPORTED.swap(false, Ordering::Relaxed) {
                tracing::info!(error = %e, "residency: SetResidencyPriority unsupported; leaving default priorities");
            }
        }
        Err(e) => {
            COUNTS[3].fetch_add(1, Ordering::Relaxed);
            static SAID: AtomicBool = AtomicBool::new(false);
            if !SAID.swap(true, Ordering::Relaxed) {
                tracing::debug!(error = %e, ?priority, "residency: SetResidencyPriority failed (said once)");
            }
        }
    }
}

#[cfg(test)]
pub(crate) fn counts() -> [u64; 4] {
    [
        COUNTS[0].load(Ordering::Relaxed),
        COUNTS[1].load(Ordering::Relaxed),
        COUNTS[2].load(Ordering::Relaxed),
        COUNTS[3].load(Ordering::Relaxed),
    ]
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;

    use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_HEAP_DESC, D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS, D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES,
        D3D12_HEAP_TYPE_DEFAULT, D3D12_HEAP_TYPE_UPLOAD, D3D12_RESIDENCY_PRIORITY_HIGH,
        D3D12_RESIDENCY_PRIORITY_LOW, D3D12_RESIDENCY_PRIORITY_MAXIMUM, D3D12_RESIDENCY_PRIORITY_MINIMUM,
        D3D12_RESIDENCY_PRIORITY_NORMAL, D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_BUFFER,
        D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COMMON,
        D3D12_RESOURCE_STATE_GENERIC_READ, D3D12_TEXTURE_LAYOUT_ROW_MAJOR, D3D12CreateDevice, ID3D12Device,
        ID3D12Heap, ID3D12Resource,
    };
    use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;

    use super::{
        DEVICE1, Priority, as_windows, counts, flag_on, for_texture_flags, kept_device1, set_heap, set_resource,
        windows_high,
    };
    use crate::amd_speed::texture_upload::RESIDENCY_SKIP;

    /// sc-streaming-28 off (another card, or the switch not set): the device is cast every call as
    /// before and nothing is kept.
    #[test]
    fn residency_skip_off_keeps_no_device() {
        for amd in [false, true] {
            crate::amd_speed::test_card(amd, || {
                // (CMAC_AMD_RESIDENCY_SKIP is not set in tests.)
                assert!(!RESIDENCY_SKIP.on());
            });
        }
        assert!(!crate::amd_speed::on_for(true, false));
        assert!(DEVICE1.get().is_none());
    }

    #[test]
    #[ignore = "requires a D3D12 device"]
    fn the_kept_device1_is_the_cast_one_on_hardware() {
        use windows::Win32::Graphics::Direct3D12::ID3D12Device1;
        use windows::core::Interface;
        let mut device: Option<ID3D12Device> = None;
        // SAFETY: plain device creation on the default adapter.
        unsafe { D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device) }.expect("D3D12CreateDevice failed");
        let device = device.expect("D3D12 device missing");
        let kept = std::sync::OnceLock::new();
        let first = kept_device1(&kept, &device).expect("ID3D12Device1").as_raw();
        let cast = device.cast::<ID3D12Device1>().expect("ID3D12Device1");
        assert_eq!(first, cast.as_raw());
        assert_eq!(kept_device1(&kept, &device).map(Interface::as_raw), Some(first));
    }

    /// What Windows already ranks highest is found by its flags, and a heap's size counts as Windows counts it
    /// (Darner 67f13888's tests, 2026-12-25).
    #[test]
    fn what_a_frame_writes_ranks_as_windows_has_it() {
        for flags in [1, 2, 4, 5, 6, 0x24] {
            assert!(windows_high(flags), "{flags:#x}");
        }
        // None; not read by shaders; simultaneous access.
        for flags in [0, 8, 0x20] {
            assert!(!windows_high(flags), "{flags:#x}");
        }
        let critical = Priority::Critical.raw().0 as u32;
        let heap = |p: Priority, bytes, windows| p.raw_of_heap(bytes, windows).0 as u32;
        assert_eq!(heap(Priority::Critical, 128 << 20, true), critical + 13);
        assert_eq!(heap(Priority::Critical, 128 << 20, false), critical);
        assert_eq!(heap(Priority::Critical, u64::MAX, true), critical + 0xFFFF);
        assert_eq!(heap(Priority::Elevated, 128 << 20, true), Priority::Elevated.raw().0 as u32);
        assert_eq!(heap(Priority::Last, 16 << 20, true), critical + 0xFFFF);
        assert!(heap(Priority::Last, 0, true) < D3D12_RESIDENCY_PRIORITY_MAXIMUM.0 as u32);
    }

    /// `CMAC_RESIDENCY_PLACED_HEAPS` is on unless turned off (LarpCity #3288's port, 2026-12-12,
    /// round 8; on by default since that evening, the user's word): read by `flag_on`.
    #[test]
    fn the_placed_heaps_switch_is_on_unless_turned_off() {
        assert!(flag_on(None));
        for off in ["0", "off", "OFF", "false", "no", " 0 "] {
            assert!(!flag_on(Some(OsStr::new(off))), "{off:?} should turn it off");
        }
        for on in ["", "1", "on", "true", "Yes"] {
            assert!(flag_on(Some(OsStr::new(on))), "{on:?} should leave it on");
        }
    }

    #[test]
    fn env_flag_defaults_on_and_respects_disable_values() {
        assert!(flag_on(None));
        assert!(flag_on(Some(OsStr::new(""))));
        assert!(flag_on(Some(OsStr::new("1"))));
        assert!(flag_on(Some(OsStr::new("on"))));
        assert!(flag_on(Some(OsStr::new("true"))));
        for off in ["0", "off", "OFF", "false", "FALSE", "no", "NO", " 0 ", "off\r\n", "\tfalse "] {
            assert!(!flag_on(Some(OsStr::new(off))), "{off:?} should disable residency priorities");
        }
    }

    #[test]
    fn the_alias_pool_switch_is_on_unless_turned_off() {
        // `alias_pool` reads CMAC_RESIDENCY_ALIAS_POOL with `flag_on`: unset is on.
        assert!(flag_on(None));
        for on in ["", "1", "on", "ON", "true", "Yes", " 1 ", "on\r\n"] {
            assert!(flag_on(Some(OsStr::new(on))), "{on:?} should keep the alias pool's priority");
        }
        for off in ["0", "off", "OFF", "false", "no", " 0 ", "0\r\n"] {
            assert!(!flag_on(Some(OsStr::new(off))), "{off:?} should leave the alias pool's priority alone");
        }
    }

    #[test]
    fn priority_ordering_stays_within_d3d12_guaranteed_range() {
        let min = D3D12_RESIDENCY_PRIORITY_MINIMUM.0 as u32;
        let low = Priority::Low.raw().0 as u32;
        let normal = D3D12_RESIDENCY_PRIORITY_NORMAL.0 as u32;
        let elevated = Priority::Elevated.raw().0 as u32;
        let critical = Priority::Critical.raw().0 as u32;
        let max = D3D12_RESIDENCY_PRIORITY_MAXIMUM.0 as u32;

        assert_eq!(low, D3D12_RESIDENCY_PRIORITY_LOW.0 as u32);
        assert_eq!(critical, D3D12_RESIDENCY_PRIORITY_HIGH.0 as u32);
        assert!(min < low);
        assert!(low < normal);
        assert!(normal < elevated);
        assert!(elevated < critical);
        assert!(critical < max);
    }

    #[test]
    fn texture_flags_classify_targets_uavs_and_read_only_textures() {
        for windows in [false, true] {
            // Plain read-only / streamed texture -> untouched WDDM NORMAL.
            assert_eq!(for_texture_flags(0, windows), None);
            // Deny-shader-resource (0x8) without RT/DS/UAV -> untouched NORMAL.
            assert_eq!(for_texture_flags(0x8, windows), None);
            // Render target, depth-stencil, or combined with UAV -> Critical.
            for flags in [0x1, 0x2, 0x1 | 0x4, 0x2 | 0x4] {
                assert_eq!(for_texture_flags(flags, windows), Some(Priority::Critical));
            }
        }
        // Compute UAV-only texture -> Elevated; with the targets, as Windows ranks it.
        assert_eq!(for_texture_flags(0x4, false), Some(Priority::Elevated));
        assert_eq!(for_texture_flags(0x4, true), Some(Priority::Critical));
    }

    #[test]
    #[ignore = "requires a D3D12 device"]
    fn set_residency_priority_succeeds_for_all_tiers_on_hardware() {
        let mut device: Option<ID3D12Device> = None;
        // SAFETY: plain device creation on the default adapter.
        unsafe { D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device) }
            .expect("D3D12CreateDevice failed");
        let device = device.expect("D3D12 device missing");

        let before = counts();

        // 1. Committed DEFAULT UAV buffer -> Elevated.
        let default_heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
        let uav_desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: 65536,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            ..Default::default()
        };
        let mut uav_buf: Option<ID3D12Resource> = None;
        // SAFETY: plain committed buffer creation.
        unsafe {
            device.CreateCommittedResource(
                &default_heap,
                D3D12_HEAP_FLAG_NONE,
                &uav_desc,
                D3D12_RESOURCE_STATE_COMMON,
                None,
                &mut uav_buf,
            )
        }
        .expect("CreateCommittedResource (default) failed");
        set_resource(&device, uav_buf.as_ref().unwrap(), Priority::Elevated);

        // 2. Committed UPLOAD buffer -> Low.
        let upload_heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_UPLOAD, ..Default::default() };
        let upload_desc = D3D12_RESOURCE_DESC { Flags: Default::default(), ..uav_desc };
        let mut upload_buf: Option<ID3D12Resource> = None;
        // SAFETY: plain committed upload buffer creation.
        unsafe {
            device.CreateCommittedResource(
                &upload_heap,
                D3D12_HEAP_FLAG_NONE,
                &upload_desc,
                D3D12_RESOURCE_STATE_GENERIC_READ,
                None,
                &mut upload_buf,
            )
        }
        .expect("CreateCommittedResource (upload) failed");
        set_resource(&device, upload_buf.as_ref().unwrap(), Priority::Low);

        // 3. Card ID3D12Heap -> Critical.
        let heap_desc = D3D12_HEAP_DESC {
            SizeInBytes: 65536,
            Properties: default_heap,
            Alignment: 0,
            Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS,
        };
        let mut card_heap: Option<ID3D12Heap> = None;
        // SAFETY: plain heap creation.
        unsafe { device.CreateHeap(&heap_desc, &mut card_heap) }.expect("CreateHeap failed");
        set_heap(&device, card_heap.as_ref().unwrap(), Priority::Critical);

        let after = counts();
        assert_eq!(after[0] - before[0], 1, "Critical heap priority should succeed");
        // (The buffer is made for unordered access: Windows' own rank stays, unless turned off.)
        assert_eq!(after[1] - before[1], u64::from(!as_windows()), "Elevated resource priority should succeed");
        assert_eq!(after[2] - before[2], 1, "Low resource priority should succeed");
        assert_eq!(after[3] - before[3], 0, "no SetResidencyPriority errors expected");
    }
}
