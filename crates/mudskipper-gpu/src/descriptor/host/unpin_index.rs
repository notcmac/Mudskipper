//! `MUD_UNPIN_INDEX=1` (off unless set; read once at the start: an index
//! switched on later would miss what slots kept before): which slots of the
//! view heap keep each host resource, kept up where a slot's resource
//! changes ([`HostHeap::keep`]), so that [`HostHeap::unpin_old`] looks at
//! the slots of the old copies handed to it and no others, however many,
//! instead of a part of the heap a second (a sixteenth, or a quarter with
//! `MUD_UNPIN_CATCHUP`): an old copy waited 5 to 21 s for its slots to be
//! looked at, 4,000 to 5,000 at a time in drive 3 of 2026-12-11, and the
//! blocks of textures they lie in could not be emptied. In shards by the
//! resource, each under a lock of its own: two short locks a change of a
//! slot's resource. Kept apart from `super` (its file stays under the size
//! the asset policy allows).

use super::*;

/// Whether the index is kept (`MUD_UNPIN_INDEX=1`), read once.
pub(super) fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = crate::switch::on("MUD_UNPIN_INDEX");
        if on {
            tracing::info!("the slots that keep each host resource are indexed for the old copies' pass (MUD_UNPIN_INDEX)");
        }
        on
    })
}

const SHARDS: usize = 16;

/// The slots (heap, slot) keeping each resource (its address as a COM
/// object), in [`SHARDS`] by the address.
type Shard = Mutex<std::collections::HashMap<usize, Vec<(usize, u32)>>>;
static INDEX: std::sync::LazyLock<[Shard; SHARDS]> = std::sync::LazyLock::new(|| std::array::from_fn(|_| Mutex::default()));

fn shard(raw: usize) -> &'static Shard {
    // (COM objects are 8-byte aligned at least: the bits above.)
    &INDEX[((raw >> 4).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 60) & (SHARDS - 1)]
}

/// Slot `index` of heap `heap` kept `was` (0: nothing) and keeps `now`
/// (0: nothing).
pub(super) fn changed(heap: usize, index: u32, was: usize, now: usize) {
    if was == now {
        return;
    }
    if was != 0 {
        let mut map = shard(was).lock().unwrap_or_else(|e| e.into_inner());
        if let Some(slots) = map.get_mut(&was) {
            slots.retain(|&s| s != (heap, index));
            if slots.is_empty() {
                map.remove(&was);
            }
        }
    }
    if now != 0 {
        let mut map = shard(now).lock().unwrap_or_else(|e| e.into_inner());
        let slots = map.entry(now).or_default();
        if !slots.contains(&(heap, index)) {
            slots.push((heap, index));
        }
    }
}

/// The slots of heap `heap` that keep `raw`, as the index has them (each is
/// looked at again under its lock: one may keep another by now).
pub(super) fn slots_of(heap: usize, raw: usize) -> Vec<u32> {
    shard(raw)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&raw)
        .map(|slots| slots.iter().filter(|&&(h, _)| h == heap).map(|&(_, s)| s).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slot_is_found_by_what_it_keeps_until_it_keeps_another() {
        // (Addresses no real object has, apart from other tests'.)
        let (heap, a, b) = (0x7000_0000_0010usize, 0x7000_0000_1000usize, 0x7000_0000_2000usize);
        changed(heap, 5, 0, a);
        changed(heap, 9, 0, a);
        changed(heap + 1, 5, 0, a);
        let mut slots = slots_of(heap, a);
        slots.sort_unstable();
        assert_eq!(slots, vec![5, 9]);
        changed(heap, 5, a, b);
        assert_eq!(slots_of(heap, a), vec![9]);
        assert_eq!(slots_of(heap, b), vec![5]);
        changed(heap, 9, a, 0);
        assert!(slots_of(heap, a).is_empty());
        assert_eq!(slots_of(heap + 1, a), vec![5]);
        changed(heap + 1, 5, a, 0);
        changed(heap, 5, b, 0);
        assert!(slots_of(heap, b).is_empty());
    }
}
