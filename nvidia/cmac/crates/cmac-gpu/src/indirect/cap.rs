//! `CMAC_DISPATCH_CAP` (on unless `0`, `off` or `false`): a dispatch of the viewport sprites'
//! particle program ([`CAPPED`]) that asks more than 65,535 groups on an axis, or more than 2^20 in
//! all, is left out.
//!
//! GPL-3.0-or-later. 2026-12-30.
//!
//! Why: cards were reported lost in explosions with this program running, behind a direct dispatch
//! and behind an indirect one. A count nothing sensible wrote runs until Windows takes the card away.
//!
//! What: a direct dispatch over the limits runs with no group (`crate::draw`). An indirect one's
//! records are copied into the list's scratch memory by [`super::unfilled`]'s pass with these limits
//! in place of its own, those over them as zeros; the title's buffer is not written.
//!
//! What it costs: that pass and a wait at this one program's indirect dispatches; at any other
//! dispatch a few compares, and nothing on the card. The pass is made where the program's pipeline
//! is, not in a recording.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::{ID3D12Device, ID3D12Resource};

use super::unfilled::{BLANK, Met};
use super::{Clamp, PART, clamp_into_at, make_from, validate_layout};
use crate::host::{HostList, host};

const SWITCH: &str = "CMAC_DISPATCH_CAP";

/// `ptfx_CS_PreRenderViewportSprite`.
const CAPPED: &str = "186de5778eb555c8";

/// The most groups of one dispatch in all; [`PART`] on an axis.
const MOST: u64 = 1 << 20;

/// The line of [`BLANK`] that says which record stays, and the one here ([`fits`]).
const RULE: [&str; 2] = [
    "copied = x <= (kind == 2u ? (1u << 20) : 65535u) && y <= 65535u && z <= 65535u;",
    "copied = max(x, max(y, z)) <= 65535u && (z == 0u || x * y <= (1u << 20) / max(z, 1u));",
];

/// Whether a dispatch of `groups` may run.
#[inline]
pub(crate) fn fits(groups: [u32; 3]) -> bool {
    // (Three axes of 16 bits each: the product fits.)
    groups.iter().all(|&n| n <= PART) && groups.iter().map(|&n| u64::from(n)).product::<u64>() <= MOST
}

/// Read once.
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| crate::draw::default_on(SWITCH))
}

/// Whether program `hash` is the one held to the limits. Asked where a pipeline is made, off every
/// recording: its pass is made here.
pub(super) fn capped(hash: &str) -> bool {
    if hash != CAPPED || !on() {
        return false;
    }
    pass();
    true
}

/// A dispatch was left out: the log hears it once a session.
#[cold]
pub(crate) fn left_out(how: &str) {
    if !SAID.swap(true, Relaxed) {
        tracing::warn!("particles: {how} dispatch of {CAPPED} asked more groups than a card runs and was left out ({SWITCH})");
    }
}
static SAID: AtomicBool = AtomicBool::new(false);

/// The records of an indirect dispatch at `src` (`stride` apart, `max` of them; `count`: the title's
/// count, if it gives one) in the list's scratch memory, those over the limits as zeros: the buffer
/// and where in it. A compute pipeline and root signature of ours are set then. `None`, with nothing
/// recorded: the title's own are to run.
pub(crate) fn held(
    list: &HostList,
    src: (&ID3D12Resource, u64),
    count: Option<(&ID3D12Resource, u64)>,
    (stride, max): (u32, u32),
) -> Option<(ID3D12Resource, u64)> {
    if max == 0 || max.div_ceil(64) > PART {
        return None;
    }
    let spec = (2, stride, max);
    let bytes = validate_layout(spec, src.1, count.map(|(_, at)| at))?;
    let (pass, met) = (pass()?, met()?);
    // (What the card found in one that ran before this.)
    if !SAID.load(Relaxed) && met.counts()[3] != 0 {
        left_out("an indirect");
    }
    let (dst, at) = list.indirect_slot(bytes)?;
    clamp_into_at(list, pass, (&dst, at), met.gpu, src, count, spec, 0).then_some((dst, at))
}

fn make(device: &ID3D12Device) -> windows::core::Result<Clamp> {
    make_from(device, &BLANK.replace(RULE[0], RULE[1]))
}

fn pass() -> Option<&'static Clamp> {
    static PASS: OnceLock<Option<Clamp>> = OnceLock::new();
    PASS.get_or_init(|| {
        make(&host()?.device)
            .inspect_err(|e| tracing::warn!(error = %e, "particles: indirect dispatches are not held to the limits, the pass could not be made ({SWITCH})"))
            .ok()
    })
    .as_ref()
}

fn met() -> Option<&'static Met> {
    static MET: OnceLock<Option<Met>> = OnceLock::new();
    MET.get_or_init(Met::new).as_ref()
}

#[cfg(test)]
mod tests {
    use super::super::{Bound, bounded};
    use super::*;

    /// Groups, and whether they run.
    const CASES: [([u32; 3], bool); 14] = [
        ([0, 0, 0], true),
        ([1, 1, 1], true),
        ([PART, 1, 1], true),
        ([1, PART, 16], true),
        ([1024, 1024, 1], true),
        ([0, PART, PART], true),
        ([PART, PART, 0], true),
        ([PART + 1, 1, 1], false),
        ([1, PART + 1, 1], false),
        ([1, 1, PART + 1], false),
        ([1024, 1024, 2], false),
        ([1025, 1024, 1], false),
        ([PART, PART, PART], false),
        ([u32::MAX; 3], false),
    ];

    #[test]
    fn a_dispatch_over_a_limit_does_not_fit() {
        for (groups, runs) in CASES {
            assert_eq!(fits(groups), runs, "{groups:?}");
        }
    }

    #[test]
    fn the_program_never_runs_in_parts_and_the_rule_replaces_one_line() {
        // In parts it would pass the cap.
        assert_eq!(bounded(CAPPED), Some(Bound::Unread));
        assert!(!capped("0000000000000000"));
        assert_eq!(BLANK.matches(RULE[0]).count(), 1);
    }

    /// The pass on Windows' software device: what fits comes out as it went in, the rest as zeros and
    /// counted.
    #[test]
    fn the_pass_leaves_out_what_does_not_fit() -> windows::core::Result<()> {
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
        use windows::Win32::Graphics::Direct3D12::*;
        use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter, IDXGIFactory4};
        use windows::core::Interface as _;

        let _alone = crate::WARP_ALONE.lock().unwrap_or_else(|e| e.into_inner());
        let records: Vec<u32> = CASES.iter().flat_map(|(groups, _)| *groups).collect();
        let wanted: Vec<u32> = CASES.iter().flat_map(|&(groups, runs)| if runs { groups } else { [0; 3] }).collect();
        // SAFETY: every buffer lives through the blocking fence wait, and each is written and read
        // inside its 4,096 mapped bytes.
        unsafe {
            let adapter = CreateDXGIFactory1::<IDXGIFactory4>()?.EnumWarpAdapter::<IDXGIAdapter>()?;
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_11_0, &mut device)?;
            let device = device.unwrap();
            let pass = make(&device)?;
            let buffer = |given: &[u32]| -> windows::core::Result<(ID3D12Resource, *mut u32)> {
                let mut made: Option<ID3D12Resource> = None;
                device.CreateCommittedResource(
                    &D3D12_HEAP_PROPERTIES {
                        Type: D3D12_HEAP_TYPE_CUSTOM,
                        CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_WRITE_BACK,
                        MemoryPoolPreference: D3D12_MEMORY_POOL_L0,
                        ..Default::default()
                    },
                    D3D12_HEAP_FLAG_NONE,
                    &crate::poolheap::buffer_desc(4096),
                    D3D12_RESOURCE_STATE_COMMON,
                    None,
                    &mut made,
                )?;
                let made = made.unwrap();
                let mut data = std::ptr::null_mut();
                made.Map(0, None, Some(&mut data))?;
                std::ptr::copy_nonoverlapping(given.as_ptr(), data.cast::<u32>(), given.len());
                Ok((made, data.cast()))
            };
            let ((title, _), (scratch, out), (met, counts)) = (buffer(&records)?, buffer(&[])?, buffer(&[])?);
            let kind = D3D12_COMMAND_LIST_TYPE_DIRECT;
            let queue: ID3D12CommandQueue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default())?;
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(kind)?;
            let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, kind, &allocator, None)?;
            let spec = (2, 12, CASES.len() as u32);
            let met_at = met.GetGPUVirtualAddress();
            assert!(super::super::record_clamp_at(&pass, &list, (&scratch, 0), met_at, (&title, 0), None, spec, 0));
            list.Close()?;
            queue.ExecuteCommandLists(&[Some(list.cast()?)]);
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?;
            queue.Signal(&fence, 1)?;
            fence.SetEventOnCompletion(1, Default::default())?;
            assert_eq!(std::slice::from_raw_parts(out, wanted.len()), wanted);
            let left_out = CASES.iter().filter(|(_, runs)| !runs).count() as u32;
            assert_eq!(std::slice::from_raw_parts(counts, 4), [0, 0, 0, left_out]);
        }
        Ok(())
    }
}
