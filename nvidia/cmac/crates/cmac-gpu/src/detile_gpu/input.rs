//! Rev 6, 2026-12-15. Pair each immutable tiled input with its output
//! lease. A burst can then use two bounded mappings without rolling the
//! shared texture upload buffer or waiting for unrelated queued work.
//! Inspired by Yotikz v2.9 (1c2450f) GPU_UPLOAD use. Here the shader
//! reads one private interval, never a mutable graphics heap.
use super::{Hold, SCRATCH_BYTES};
use crate::{cardmem::Figures, host::Host, hostmem::Pool};
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::{OnceLock, RwLock};
use windows::Win32::Graphics::Direct3D12::*;

/// 2026-12-15: trace actual placement, including the ordinary queue on
/// contention, oversized input, or a failed allocation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Kind {
    Shared,
    Paired,
    Card,
}

pub(super) struct Mapping {
    buffer: ID3D12Resource,
    data: AtomicPtr<u8>,
    kind: Kind,
}

impl Mapping {
    /// # Safety
    /// 2026-12-15: data must remain mapped writable for SCRATCH_BYTES
    /// while buffer lives. Only this arena may allocate ranges from it.
    pub(super) unsafe fn new(buffer: ID3D12Resource, data: *mut u8, card: bool) -> Option<Self> {
        (!data.is_null()).then(|| Self {
            buffer,
            data: AtomicPtr::new(data),
            kind: if card { Kind::Card } else { Kind::Paired },
        })
    }
}

#[derive(Default)]
enum Slot {
    #[default]
    Cold,
    Ready(Mapping),
    Disabled,
}

#[derive(Default)]
pub(super) struct Input(RwLock<Slot>);

/// 2026-12-15: require explicit D3D12 support for this experiment.
/// A large BAR alone or an unsupported feature query is insufficient.
pub(super) fn supported(device: &ID3D12Device) -> bool {
    let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS16::default();
    // SAFETY: the query writes one options structure of the specified size.
    let result = unsafe {
        device.CheckFeatureSupport(
            D3D12_FEATURE_D3D12_OPTIONS16,
            (&raw mut options).cast(),
            size_of_val(&options) as u32,
        )
    };
    result.is_ok() && options.GPUUploadHeapSupported.as_bool() && !crate::hwinfo::no_bar() && !crate::hwinfo::no_bar_for("detile")
}

/// 2026-12-15: protect the existing texture reserve even if the driver
/// budget shrinks after load. Unknown capacity never admits new card work.
fn room(f: Figures, extra: u64) -> bool {
    f.used.saturating_add(f.reserve()).saturating_add(extra) < f.target()
}

fn allocate(host: &Host) -> Option<Mapping> {
    if crate::rev5::upload()
        && supported(&host.device)
        && crate::cardmem::figures().is_some_and(|f| room(f, SCRATCH_BYTES))
        && crate::cardmem::may_place(SCRATCH_BYTES)
        && let Some((resource, data)) = host.card_mapped_buffer(Pool::Upload, SCRATCH_BYTES)
        // SAFETY: a private, persistently mapped buffer of the requested size.
        && let Some(mapping) = unsafe { Mapping::new(resource, data, true) }
    {
        return Some(mapping);
    }
    let (resource, data) = host.upload_buffer(Pool::Upload, SCRATCH_BYTES)?;
    // SAFETY: the host keeps this new private upload buffer mapped as above.
    unsafe { Mapping::new(resource, data, false) }
}

/// 2026-12-15: the original queue remains available on every miss.
/// Only range retirement on native NVIDIA is eligible.
pub(super) fn write(
    host: &Host,
    hold: &Hold<ID3D12Resource>,
    source: &[u8],
) -> Option<(ID3D12Resource, u64, Kind)> {
    static NATIVE: OnceLock<bool> = OnceLock::new();
    if !*NATIVE.get_or_init(|| !crate::host::on_wine() && host.is_discrete_nvidia()) {
        return None;
    }
    capture(
        hold,
        source,
        || allocate(host),
        || crate::cardmem::last_figures().is_some_and(|f| !room(f, 0)),
    )
}

/// 2026-12-15: never wait for the worker creating a mapping. The pool
/// lock is already released. A reader lock protects the COM mapping
/// during a copy, and each writer owns a distinct one-use interval.
pub(super) fn capture(
    hold: &Hold<ID3D12Resource>,
    source: &[u8],
    make: impl FnOnce() -> Option<Mapping>,
    under_pressure: impl FnOnce() -> bool,
) -> Option<(ID3D12Resource, u64, Kind)> {
    let at = hold.1.as_ref()?.claim_input(source.len() as u64)?;
    let slot = &hold.0.input.0;
    let mut guard = slot.try_read().ok()?;
    if matches!(*guard, Slot::Cold) {
        drop(guard);
        let mut init = slot.try_write().ok()?;
        if matches!(*init, Slot::Cold) {
            *init = match make() {
                Some(mapping) => {
                    tracing::info!(kind = ?mapping.kind, bytes = SCRATCH_BYTES, "rev6 detile input");
                    Slot::Ready(mapping)
                }
                None => Slot::Disabled,
            };
        }
        drop(init);
        guard = slot.try_read().ok()?;
    }
    let Slot::Ready(mapping) = &*guard else {
        return None;
    };
    if mapping.kind == Kind::Card && under_pressure() {
        // 2026-12-15: relinquish the pool's owner only. Prepared and
        // submitted consumers keep their COM references through retirement.
        // Stay on the shared queue to avoid promotion/demotion churn.
        drop(guard);
        if let Ok(mut writer) = slot.try_write() {
            let old = std::mem::replace(&mut *writer, Slot::Disabled);
            drop(writer);
            drop(old);
            tracing::info!("rev6 detile input returned to shared upload under memory pressure");
        }
        return None;
    }
    // SAFETY: the output lease bounds this same offset in the equally
    // sized input buffer and forbids another write until all GPU users
    // have retired. The tiled source cannot alias our private mapping.
    // Never read write-combined memory. Drain writes before publishing
    // the job to a submission worker on a different core.
    unsafe {
        let dst = mapping.data.load(Ordering::Relaxed).add(at as usize);
        std::ptr::copy_nonoverlapping(source.as_ptr(), dst, source.len());
        #[cfg(target_arch = "x86_64")]
        std::arch::x86_64::_mm_sfence();
    }
    Some((mapping.buffer.clone(), at, mapping.kind))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-12-15: allow an 8 GiB card with room, preserve the current
    /// texture reserve near its limit, and reject overflow or lost budget.
    #[test]
    fn card_input_leaves_the_existing_texture_reserve_alone() {
        let mut f = Figures {
            budget: 8 << 30,
            system: 8 << 30,
            used: 5 << 30,
        };
        assert!(room(f, SCRATCH_BYTES));
        f.used = f.target() - f.reserve() - SCRATCH_BYTES;
        assert!(!room(f, SCRATCH_BYTES));
        assert!(room(f, 0));
        f.budget /= 2;
        assert!(!room(f, 0));
        f.used = u64::MAX;
        assert!(!room(f, SCRATCH_BYTES));
        f.budget = 0;
        f.used = 0;
        assert!(!room(f, 0));
    }
}
