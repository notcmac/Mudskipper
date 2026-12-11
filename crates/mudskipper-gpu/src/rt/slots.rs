//! View heap slots kept null for host ray tracing (`plan-dxr-port.md`,
//! decision D3, option (a)).
//!
//! larp's replacement shaders were written for a heap of 1,000,000 views and
//! read slots 606,782 and 999,999 as null views. Mudskipper's view heaps on
//! AMD are larger (2^21 views, the raw twins after them up to 2^22,
//! `MUD_RAW_VIEWS`), and those two slots lie among the title's or the
//! dynamic ones. While host ray tracing is on ([`on`]) nothing is written to
//! them, so they stay the null views every slot of a host heap starts as
//! (`descriptor::host`'s `fill_null`):
//!
//! - a view of the title's that would be mirrored there is not made
//!   (counted, and said once with its slot: the title did use the slot);
//! - they are never handed out as dynamic slots (marked taken when the heap
//!   is made, so no chunk that holds one is taken whole either);
//! - and every write of a single descriptor to a slot of a host view heap,
//!   made in place or copied in from this thread's staging slot, goes
//!   nowhere for them ([`held`], [`sink`]).
//!
//! The raw twins are untouched (theirs are other slots). With host ray
//! tracing off nothing here does anything.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::*;

/// The slots kept null, in order.
pub(crate) const RESERVED: [u32; 2] = [606_782, 999_999];

/// Whether slot `index` of a host view heap is kept null now.
#[inline]
pub(crate) fn held(index: u32) -> bool {
    (index == RESERVED[0] || index == RESERVED[1]) && on()
}

/// Whether the slots are kept null: host ray tracing is on with larp's build
/// of the replacements. Their `wide` build (`MUD_RT_REPLACE_WIDE`,
/// `super::replace::Variant`) clamps to the last raw twin and reads neither
/// slot as null, so there the title's views are made in them as everywhere.
pub(crate) fn on() -> bool {
    super::contract::on() && !super::replace::wide()
}

/// A slot of a view heap the card does not see, which takes what would have
/// been written to a slot kept null; `None` for any other slot, or when it
/// cannot be made. Nothing ever reads it.
pub(crate) fn sink(index: u32) -> Option<D3D12_CPU_DESCRIPTOR_HANDLE> {
    struct Sink(Option<(ID3D12DescriptorHeap, usize)>);
    // SAFETY: descriptor heaps are free-threaded, and nothing reads the slot.
    unsafe impl Send for Sink {}
    // SAFETY: as above.
    unsafe impl Sync for Sink {}
    static SINK: OnceLock<Sink> = OnceLock::new();
    if !held(index) {
        return None;
    }
    let sink = SINK.get_or_init(|| {
        let host = crate::host::host();
        Sink(host.and_then(|host| {
            // SAFETY: plain heap creation.
            let heap: ID3D12DescriptorHeap = unsafe {
                host.device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                    NumDescriptors: 1,
                    ..Default::default()
                })
            }
            .ok()?;
            // SAFETY: a live heap.
            let start = unsafe { heap.GetCPUDescriptorHandleForHeapStart().ptr };
            Some((heap, start))
        }))
    });
    sink.0.as_ref().map(|&(_, ptr)| D3D12_CPU_DESCRIPTOR_HANDLE { ptr })
}

/// Marks the slots kept null that lie among the dynamic slots of a view
/// heap of `count` title slots taken, in `taken` (a flag per dynamic slot,
/// from slot `count` on), so they are never handed out. How many it
/// marked, which the heap's count of free slots loses.
pub(crate) fn reserve_dynamic(count: u32, taken: &mut [bool]) -> u32 {
    if !on() {
        return 0;
    }
    let mut marked = 0;
    for index in RESERVED {
        if let Some(t) = index.checked_sub(count).and_then(|at| taken.get_mut(at as usize))
            && !*t
        {
            *t = true;
            marked += 1;
        }
    }
    marked
}

/// Views of the title's not made in a slot kept null.
static REFUSED: AtomicU64 = AtomicU64::new(0);

/// A view of the title's at slot `index`, kept null, is not made: counted,
/// the first at each slot said.
pub(crate) fn refused(index: u32) {
    static SAID: [std::sync::Once; 2] = [std::sync::Once::new(), std::sync::Once::new()];
    REFUSED.fetch_add(1, Relaxed);
    if let Some(at) = RESERVED.iter().position(|&r| r == index) {
        SAID[at].call_once(|| {
            tracing::warn!(
                slot = index,
                "host ray tracing: the title writes a view to a heap slot kept null for the replacement shaders; \
                 it is not made there (counted)"
            );
        });
    }
}

/// Views of the title's not made in a slot kept null since the start.
pub(crate) fn refused_count() -> u64 {
    REFUSED.load(Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A set of no replacements, for a test's thread to turn host ray
    /// tracing on with (`super::super::contract::use_here`).
    fn none() -> &'static super::super::replace::Set {
        Box::leak(Box::default())
    }

    #[test]
    fn slots_are_held_only_while_host_ray_tracing_is_on() {
        super::super::contract::use_here(None);
        if on() {
            eprintln!("skipped: host ray tracing is on in the test's environment");
            return;
        }
        assert!(!held(999_999) && !held(606_782));
        let mut taken = vec![false; 1 << 20];
        assert_eq!(reserve_dynamic(4096, &mut taken), 0);
        assert!(!taken.iter().any(|t| *t));

        super::super::contract::use_here(Some(none()));
        assert!(held(999_999) && held(606_782));
        assert!(!held(999_998) && !held(606_783) && !held(0) && !held(2_097_151));
        // Dynamic slots from 4096 on: both lie among them.
        assert_eq!(reserve_dynamic(4096, &mut taken), 2);
        assert!(taken[(606_782 - 4096) as usize] && taken[(999_999 - 4096) as usize]);
        assert_eq!(taken.iter().filter(|t| **t).count(), 2);
        // Marked once.
        assert_eq!(reserve_dynamic(4096, &mut taken), 0);
        // Title slots past both: none among the dynamic ones.
        let mut later = vec![false; 1 << 20];
        assert_eq!(reserve_dynamic(1_000_000, &mut later), 0);
        // One among them.
        let mut some = vec![false; 1 << 20];
        assert_eq!(reserve_dynamic(700_000, &mut some), 1);
        super::super::contract::use_here(None);
    }

    /// With host ray tracing on, a host view heap keeps both slots null:
    /// a view written there by any single-descriptor path stays null, and
    /// neither is a dynamic slot to hand out; next to them a write lands.
    #[test]
    fn host_heaps_keep_the_slots_null() {
        let Some(host) = crate::host::host() else {
            eprintln!("skipped: no host device");
            return;
        };
        super::super::contract::use_here(Some(none()));
        let made = crate::descriptor::host::HostHeap::new(false, 4096);
        let Some(heap) = made else {
            super::super::contract::use_here(None);
            eprintln!("skipped: no host view heap");
            return;
        };
        if crate::descriptor::host::HostHeap::slot_bytes(&heap, 999_999).is_none() {
            super::super::contract::use_here(None);
            eprintln!("skipped: the host's view heaps are smaller than 1,000,000 views");
            return;
        }
        let null = heap.slot_bytes(999_998).expect("a slot of the heap");
        let (buffer, _) = host.upload_buffer(65_536).expect("an upload buffer");
        for index in [999_998, 999_999, 606_782, 606_781] {
            heap.raw_at(index, &buffer, 0, 256);
        }
        heap.make_null(606_781);
        let read = |index| heap.slot_bytes(index).expect("a slot of the heap");
        assert_ne!(read(999_998), null, "a write next to the slots lands");
        assert_eq!(read(999_999), null, "slot 999,999 stays null");
        assert_eq!(read(606_782), null, "slot 606,782 stays null");
        assert_eq!(read(606_781), null);
        for index in RESERVED {
            assert_eq!(heap.dynamic_taken(index), Some(true), "slot {index} is no dynamic slot to hand out");
        }
        assert_eq!(heap.dynamic_taken(999_997), Some(false));
        super::super::contract::use_here(None);
    }
}
