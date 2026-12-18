//! Rev 6, 2026-12-15: repeated mip uploads often have identical shape.
//! GetCopyableFootprints here always uses one subresource and base offset
//! zero. Its answer depends on the full descriptor and subresource, not on
//! the resource's identity. Keep a fixed number of values local to each
//! worker, with no global lock or heap allocation under the mip store lock.
use std::cell::Cell;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_RESOURCE_DESC,
};

pub(super) type Value = (D3D12_PLACED_SUBRESOURCE_FOOTPRINT, u32, u64, u64);

#[derive(Clone, Copy)]
struct Entry {
    desc: D3D12_RESOURCE_DESC,
    sub: u32,
    value: Value,
}

const SLOTS: usize = 32;
thread_local! {
    static RECENT: [Cell<Option<Entry>>; SLOTS] = const { [const { Cell::new(None) }; SLOTS] };
}

pub(super) fn get(
    d: &D3D12_RESOURCE_DESC,
    sub: u32,
    query: impl FnOnce() -> Option<Value>,
) -> Option<Value> {
    // 2026-12-15: dimensions tend to be powers of two. Distribute their
    // high bits before indexing. An index match alone is never a hit.
    let size = d.Width ^ (u64::from(d.Height) << 19) ^ (d.Format.0 as u64).rotate_left(42);
    let index = (size.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> (64 - SLOTS.ilog2())) as usize;
    let slot = (index ^ sub as usize) & (SLOTS - 1);
    RECENT.with(|entries| lookup(&entries[slot], d, sub, query))
}

fn lookup(
    cell: &Cell<Option<Entry>>,
    d: &D3D12_RESOURCE_DESC,
    sub: u32,
    query: impl FnOnce() -> Option<Value>,
) -> Option<Value> {
    if let Some(entry) = cell.get()
        && entry.sub == sub
        && entry.desc == *d
    {
        return Some(entry.value);
    }
    let value = query()?;
    cell.set(Some(Entry {
        desc: *d,
        sub,
        value,
    }));
    Some(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-12-15: even in a forced collision, the exact descriptor and
    /// subresource must match. A failed driver query cannot become a hit.
    #[test]
    fn collisions_distinguish_mips_and_descriptor_fields_and_retry_failures() {
        let slot = Cell::new(None);
        let mut d = D3D12_RESOURCE_DESC {
            Width: 256,
            Height: 256,
            ..Default::default()
        };
        let first = (Default::default(), 64, 1024, 65536);
        let second = (Default::default(), 32, 512, 16384);
        assert!(lookup(&slot, &d, 0, || None).is_none());
        assert_eq!(lookup(&slot, &d, 0, || Some(first)), Some(first));
        assert_eq!(
            lookup(&slot, &d, 0, || panic!("duplicate query")),
            Some(first)
        );
        assert_eq!(lookup(&slot, &d, 1, || Some(second)), Some(second));
        d.Alignment = 65536;
        assert!(lookup(&slot, &d, 1, || None).is_none());
        assert_eq!(lookup(&slot, &d, 1, || Some(first)), Some(first));
        d.SampleDesc.Count = 2;
        assert_eq!(lookup(&slot, &d, 1, || Some(second)), Some(second));
    }
}
