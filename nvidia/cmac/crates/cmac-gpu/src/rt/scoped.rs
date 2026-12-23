//! `CMAC_RT_SCOPED_BARRIERS` (on unless `0`): the unordered access barriers before, between
//! and after a call's structure builds name the buffers they are for, where each was one
//! barrier over everything the card writes.
//!
//! Ported from vodka (skuza-oss/vodka), v0.9.0 (e71f45a), `crates/larp-gpu/src/rt.rs`
//! (`scoped_rt_barriers`, `UavResources`, `scoped_uav_barriers`, `uav_barriers_or_global`,
//! `rt_barriers`, `build_barriers`) with its tests. GPL-3.0-or-later. 2026-12-22. Vodka has
//! it off unless `LARP_RT_SCOPED_BARRIERS=1`; on here by the owner's word of the same day.
//!
//! What is named: the structures' buffers, the layer's scratch, every host copy the call's
//! jobs read or use as scratch (the title's scratch is among them, `super::COPIES`), and the
//! pool and the counters where a pass of the call wrote them. More than 32 of them, or none
//! known: the one global barrier as before.
//! Not the same as `CMAC_RT_SCOPED` (`crate::rev4`): that one narrows only a scratch conflict
//! between two builds of one call, and leaves the barriers before and after alone.

use std::sync::{Arc, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::Interface;

use super::{uav_barrier, uav_barrier_for};

/// More distinct buffers than this in one barrier call: one global barrier instead.
const MOST: usize = 32;

fn setting(value: Option<&str>) -> bool {
    !value.is_some_and(|v| matches!(v.trim(), "0" | "off"))
}

/// `CMAC_RT_SCOPED_BARRIERS` (read once; on unless `0` or `off`).
pub(super) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = setting(std::env::var("CMAC_RT_SCOPED_BARRIERS").ok().as_deref());
        tracing::info!(
            "host ray tracing: the barriers around structure builds {} (CMAC_RT_SCOPED_BARRIERS)",
            if on { "name their buffers" } else { "are over everything the card writes" }
        );
        on
    })
}

/// One barrier a distinct resource, in first-seen order; the global one past [`MOST`] of
/// them, or for none.
fn barriers_for<'a>(resources: impl IntoIterator<Item = &'a ID3D12Resource>) -> Vec<D3D12_RESOURCE_BARRIER> {
    let mut seen: Vec<usize> = Vec::new();
    let mut out = Vec::new();
    for r in resources {
        let key = r.as_raw() as usize;
        if seen.contains(&key) {
            continue;
        }
        if out.len() == MOST {
            return vec![uav_barrier()];
        }
        seen.push(key);
        out.push(uav_barrier_for(r));
    }
    if out.is_empty() { vec![uav_barrier()] } else { out }
}

/// What one call's builds read and write, for its barriers. Nothing is gathered with the
/// switch off, and every barrier is the global one.
#[derive(Default)]
pub(super) struct Order {
    on: bool,
    /// The host copies the jobs read, or have as scratch, that shaders can write.
    inputs: Vec<ID3D12Resource>,
    /// The buffers the structures are built into.
    built: Vec<ID3D12Resource>,
}

impl Order {
    /// For a call whose jobs use `copies`.
    pub(super) fn of(copies: &[(Arc<crate::shadow::Shadow>, u64, u64)]) -> Order {
        if !on() {
            return Order::default();
        }
        let mut order = Order { on: true, ..Order::default() };
        for (copy, ..) in copies {
            // (Past the limit the barrier is the global one, whatever else is named.)
            if order.inputs.len() > MOST {
                break;
            }
            // (An upload-only buffer cannot have an unordered access hazard.)
            if !order.inputs.iter().any(|r| r.as_raw() == copy.buffer.as_raw())
                && copy.host_shape().1.contains(D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS)
            {
                order.inputs.push(copy.buffer.clone());
            }
        }
        order
    }

    /// A structure is built into `resource`.
    pub(super) fn built(&mut self, resource: &ID3D12Resource) {
        if self.on && self.built.len() <= MOST && !self.built.iter().any(|r| r.as_raw() == resource.as_raw()) {
            self.built.push(resource.clone());
        }
    }

    /// The barriers that order everything of the call, and `also`.
    pub(super) fn barriers(&self, also: &[Option<&ID3D12Resource>]) -> Vec<D3D12_RESOURCE_BARRIER> {
        if !self.on {
            return vec![uav_barrier()];
        }
        barriers_for(self.built.iter().chain(also.iter().copied().flatten()).chain(&self.inputs))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(b: &D3D12_RESOURCE_BARRIER) -> usize {
        assert_eq!(b.Type, D3D12_RESOURCE_BARRIER_TYPE_UAV);
        // SAFETY: an unordered access barrier (asserted).
        unsafe { b.Anonymous.UAV.pResource.as_ref().map_or(0, |r| r.as_raw() as usize) }
    }

    /// Distinct buffers on the software adapter; `None` without one.
    fn buffers(n: usize) -> Option<Vec<ID3D12Resource>> {
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
        use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
        use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter, IDXGIFactory4};
        // SAFETY: plain device and buffer creation on the software adapter.
        unsafe {
            let factory: IDXGIFactory4 = CreateDXGIFactory1().ok()?;
            let adapter: IDXGIAdapter = factory.EnumWarpAdapter().ok()?;
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_11_0, &mut device).ok()?;
            let device = device?;
            let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: 256,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                ..Default::default()
            };
            (0..n)
                .map(|_| {
                    let mut buffer: Option<ID3D12Resource> = None;
                    device
                        .CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut buffer)
                        .ok()?;
                    buffer
                })
                .collect()
        }
    }

    #[test]
    fn on_unless_0_and_off_is_one_global_barrier() {
        for value in [None, Some(""), Some("1"), Some("on")] {
            assert!(setting(value), "{value:?}");
        }
        assert!(!setting(Some(" 0 ")) && !setting(Some("off")));
        let Some(b) = buffers(2) else { return };
        let mut order = Order::default();
        order.built(&b[0]);
        assert!(order.built.is_empty(), "nothing is gathered with the switch off");
        let barriers = order.barriers(&[Some(&b[1])]);
        assert_eq!(barriers.iter().map(target).collect::<Vec<_>>(), [0]);
    }

    // vodka v0.9.0 `scoped_limit_counts_distinct_resources_only`.
    #[test]
    fn scoped_limit_counts_distinct_resources_only() {
        let Some(b) = buffers(MOST + 1) else { return };
        for n in [1, 2, MOST] {
            let barriers = barriers_for(b[..n].iter().cycle().take(4096));
            assert_eq!(
                barriers.iter().map(target).collect::<Vec<_>>(),
                b[..n].iter().map(|r| r.as_raw() as usize).collect::<Vec<_>>()
            );
        }
        assert_eq!(barriers_for(b.iter().cycle().take(4096)).iter().map(target).collect::<Vec<_>>(), [0]);
        assert_eq!(barriers_for(std::iter::empty()).iter().map(target).collect::<Vec<_>>(), [0]);
    }

    #[test]
    fn a_calls_barriers_name_what_it_builds_uses_and_reads_once_each() {
        let Some(b) = buffers(4) else { return };
        let mut order = Order { on: true, inputs: vec![b[2].clone(), b[0].clone()], built: Vec::new() };
        order.built(&b[0]);
        order.built(&b[1]);
        order.built(&b[0]);
        let named: Vec<_> = order.barriers(&[Some(&b[3]), None]).iter().map(target).collect();
        assert_eq!(named, [0, 1, 3, 2].map(|i: usize| b[i].as_raw() as usize));
    }
}
