//! `MUD_GI_BARRIERS` (a test, off by default, 2026-12-11, the black shade
//! with host ray tracing): full waits around the dispatches of the GI
//! chain, to tell a race between its passes (one reading what another has
//! not finished writing, or a stale copy) from the rest. If the shade lights
//! with it, the dumps then name the pair.
//!
//! - `1`: before and after each dispatch, direct or indirect, of a program
//!   of the GI chain (its name holds one of [`GI_NAMES`]: every replaced
//!   ray-tracing stage, b58e, 3592, f22a and the reflections', and the
//!   title's passes around them), a full unordered access barrier (no
//!   resource) and an aliasing barrier (no resources);
//! - `2`: the same around every compute dispatch;
//! - `3`: as `2`, and before each submission of the title's lists the
//!   drawing queue's work so far is finished first: a fence of ours
//!   signalled behind it and waited for on the CPU, at most [`DRAIN_MS`]
//!   ms (a queue held by a wait the title meets only later is not waited
//!   for forever; those times are counted).
//!
//! Every 10 s a line: the dispatches waited around, the drains and those
//! that ran out of time.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Foundation::{HANDLE, WAIT_TIMEOUT};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

use crate::pipeline::host::HostPipeline;

/// Parts of the names of the GI chain's programs, as
/// `crate::host::costs::name_of` gives them (a replaced program's with
/// `[host RT <hash>]`).
const GI_NAMES: [&str; 14] = [
    "[host RT ",
    "ScreenProbes",
    "FinalGather",
    "IrradianceCache",
    "Primary_",
    "LightMixer",
    "TemporalResolve",
    "RaytracingResolve",
    "RayMiss",
    "ResolveScreenSpace",
    "SpatialFilter",
    "RayPrePass",
    "Tiling_Generate",
    "RayBudgeting",
];

/// The longest a drain waits on the CPU ([`drain`]).
const DRAIN_MS: u32 = 2000;

/// `MUD_GI_BARRIERS`'s value: `1` to `3`; anything else `0`. Pure.
fn parse(value: Option<&str>) -> u8 {
    match value.map(str::trim) {
        Some("1") => 1,
        Some("2") => 2,
        Some("3") => 3,
        _ => 0,
    }
}

/// The mode (`MUD_GI_BARRIERS`), read once.
pub(crate) fn mode() -> u8 {
    static MODE: OnceLock<u8> = OnceLock::new();
    *MODE.get_or_init(|| {
        let mode = parse(std::env::var("MUD_GI_BARRIERS").ok().as_deref());
        if mode > 0 {
            tracing::warn!(
                mode,
                "full waits around the GI chain's dispatches (MUD_GI_BARRIERS): 1 its programs, 2 every compute dispatch, 3 and the queue drained before each submission"
            );
        }
        mode
    })
}

/// Whether a program named `name` is one of the GI chain's. Pure.
fn gi_name(name: &str) -> bool {
    GI_NAMES.iter().any(|part| name.contains(part))
}

/// Whether `mode` waits around a dispatch of a compute (`compute`) program
/// that is the GI chain's or not (`gi`, asked only for mode 1). Pure.
fn waits(mode: u8, compute: bool, gi: impl FnOnce() -> bool) -> bool {
    compute
        && match mode {
            0 => false,
            1 => gi(),
            _ => true,
        }
}

/// Since the last line: the dispatches waited around (each twice), the
/// drains, and the drains that ran out of time.
static WAITED: AtomicU64 = AtomicU64::new(0);
static DRAINS: AtomicU64 = AtomicU64::new(0);
static DRAINS_LATE: AtomicU64 = AtomicU64::new(0);

/// Every 10 s: what was done since the line before.
fn line() {
    static LAST: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    let Ok(mut last) = LAST.try_lock() else { return };
    let now = std::time::Instant::now();
    match *last {
        Some(t) if now - t < std::time::Duration::from_secs(10) => return,
        None => {
            *last = Some(now);
            return;
        }
        _ => {}
    }
    *last = Some(now);
    tracing::info!(
        mode = mode(),
        dispatches = WAITED.swap(0, Relaxed),
        drains = DRAINS.swap(0, Relaxed),
        drains_out_of_time = DRAINS_LATE.swap(0, Relaxed),
        "GI barriers since the last line (MUD_GI_BARRIERS): dispatches waited around, queue drains before submissions"
    );
}

/// Before or after a dispatch of `p` recorded in `list`: the full waits
/// [`mode`] asks for, a full unordered access barrier and an aliasing
/// barrier, neither naming a resource.
pub(crate) fn around(list: &crate::host::HostList, p: &HostPipeline, after: bool) {
    let mode = mode();
    if mode == 0 || !waits(mode, p.compute, || gi_name(&crate::host::costs::name_of(p))) {
        return;
    }
    let barriers = [
        D3D12_RESOURCE_BARRIER { Type: D3D12_RESOURCE_BARRIER_TYPE_UAV, ..Default::default() },
        D3D12_RESOURCE_BARRIER { Type: D3D12_RESOURCE_BARRIER_TYPE_ALIASING, ..Default::default() },
    ];
    // SAFETY: an open list; barriers that name no resource.
    unsafe { list.list.ResourceBarrier(&barriers) };
    if after {
        WAITED.fetch_add(1, Relaxed);
    }
    line();
}

/// The fence and event of the drains ([`drain`]).
struct Drain {
    fence: ID3D12Fence,
    /// The event's handle.
    event: usize,
    /// The last value signalled.
    value: u64,
}

// SAFETY: a fence (free-threaded) and an event's handle, used behind a lock.
unsafe impl Send for Drain {}

/// With mode 3, before a submission to `queue`: what was sent to it before
/// is finished first (a fence of ours signalled behind it, waited for on
/// the CPU for at most [`DRAIN_MS`] ms).
pub(crate) fn drain(queue: &ID3D12CommandQueue, device: &ID3D12Device) {
    if mode() < 3 {
        return;
    }
    static DRAIN: Mutex<Option<Drain>> = Mutex::new(None);
    let mut drain = DRAIN.lock().unwrap_or_else(|e| e.into_inner());
    if drain.is_none() {
        // SAFETY: plain creations.
        let made = unsafe { device.CreateFence::<ID3D12Fence>(0, D3D12_FENCE_FLAG_NONE) }
            .and_then(|fence| unsafe { CreateEventW(None, false, false, None) }.map(|event| (fence, event)));
        match made {
            Ok((fence, event)) => *drain = Some(Drain { fence, event: event.0 as usize, value: 0 }),
            Err(error) => {
                static ONCE: std::sync::Once = std::sync::Once::new();
                ONCE.call_once(|| tracing::warn!(%error, "MUD_GI_BARRIERS=3: no fence or event for the drains; none is made"));
                return;
            }
        }
    }
    let Some(d) = drain.as_mut() else { return };
    d.value += 1;
    let event = HANDLE(d.event as *mut _);
    // SAFETY: our fence and event; the queue is live.
    let late = unsafe {
        if queue.Signal(&d.fence, d.value).is_err() {
            return;
        }
        d.fence.GetCompletedValue() < d.value
            && d.fence.SetEventOnCompletion(d.value, event).is_ok()
            && WaitForSingleObject(event, DRAIN_MS) == WAIT_TIMEOUT
    };
    DRAINS.fetch_add(1, Relaxed);
    if late {
        DRAINS_LATE.fetch_add(1, Relaxed);
    }
    line();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mode_is_read_from_one_to_three_and_else_off() {
        assert_eq!(parse(None), 0);
        assert_eq!(parse(Some("0")), 0);
        assert_eq!(parse(Some(" 2 ")), 2);
        assert_eq!(parse(Some("3")), 3);
        assert_eq!(parse(Some("4")), 0);
        assert_eq!(parse(Some("on")), 0);
    }

    #[test]
    fn mode_one_waits_around_the_gi_chain_alone_and_two_around_every_dispatch() {
        assert!(gi_name("CS_IrradianceCache_GatherVBuffer_WithFar [host RT b58eb3ca6ee46427]"));
        assert!(gi_name("CS_FinalGather_0_1_1_0"));
        assert!(gi_name("CS_ScreenProbes_RadianceSpatialFilter"));
        assert!(!gi_name("CS_GeneratePowerOfTwoMips"));
        assert!(!waits(0, true, || true));
        assert!(waits(1, true, || true));
        assert!(!waits(1, true, || false));
        assert!(waits(2, true, || false));
        assert!(waits(3, true, || false));
        assert!(!waits(2, false, || true));
    }
}
