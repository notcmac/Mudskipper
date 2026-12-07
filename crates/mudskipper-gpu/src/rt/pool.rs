//! The card memory behind host ray tracing's reserved buffers
//! ([`super::sparse`]): heaps of buffer tiles cut into pieces of one size
//! each (a chunk of a structure block, 64 KiB, or of the positions' pool,
//! 1 MiB), and the free runs of a range of bytes that the positions' pool
//! and the prebuilt structures' slabs are cut from ([`Runs`]).
//!
//! Ported from larp (`larp-gpu\src\heaps.rs`'s card tiles and `rt.rs`'s
//! `Runs`), on the pattern of Mudskipper's own tile pool for textures
//! (`crate::tiles`, `take` and `give_back`). The heaps are buffer-only
//! (`D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS`, which every resource heap tier
//! takes for a buffer's tiles), kept apart from the textures' tiles:
//! a tile must never be mapped into a structure buffer and any other buffer
//! at once ("Acceleration structure memory restrictions" in the DXR
//! specification), and a piece goes back here only after its mapping to
//! NULL has run (`sparse::send`, through `crate::host::retire`).
//!
//! Every heap is set to the high residency priority (`crate::vram::keep_first`):
//! the system moves it out of the card's memory last. Its bytes count in
//! [`heap_bytes`], which the room line and the recorder read
//! (`sparse::card_bytes`).

#![allow(dead_code, reason = "the API phase 5's builds use; until then only the tests call it")]

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use windows::Win32::Graphics::Direct3D12::*;

/// D3D12's tile.
pub(crate) const TILE: u64 = D3D12_TILED_RESOURCE_TILE_SIZE_IN_BYTES as u64;

/// A heap's bytes: 32 MiB (512 chunks of a structure block, 32 of the
/// positions' pool). One heap of each piece size is kept when it empties,
/// so a structure freed and another made does not make a heap again.
pub(crate) const HEAP_BYTES: u64 = 32 << 20;

/// Free runs of a range of bytes, taken first fit: offset to length, none
/// touching another (larp `rt.rs` `Runs`). The positions' pool and each
/// slab of prebuilt structures are one.
pub(crate) struct Runs(BTreeMap<u64, u64>);

impl Runs {
    /// `len` bytes, all free.
    pub(crate) fn new(len: u64) -> Runs {
        Runs(if len > 0 { BTreeMap::from([(0, len)]) } else { BTreeMap::new() })
    }

    /// The first free run of `len` bytes (`len` > 0).
    pub(crate) fn take(&mut self, len: u64) -> Option<u64> {
        if len == 0 {
            return None;
        }
        let (&at, &free) = self.0.iter().find(|e| *e.1 >= len)?;
        self.0.remove(&at);
        if free > len {
            self.0.insert(at + len, free - len);
        }
        Some(at)
    }

    /// `len` bytes at `at` free again, joined with the free runs beside them.
    pub(crate) fn give(&mut self, at: u64, len: u64) {
        if len == 0 {
            return;
        }
        let (mut from, mut n) = (at, len);
        if let Some((&before, &l)) = self.0.range(..at).next_back()
            && before + l == at
        {
            self.0.remove(&before);
            from = before;
            n += l;
        }
        if let Some(l) = self.0.remove(&(at + len)) {
            n += l;
        }
        self.0.insert(from, n);
    }

    /// The free bytes.
    pub(crate) fn free(&self) -> u64 {
        self.0.values().sum()
    }

    /// The free runs.
    #[cfg(test)]
    pub(crate) fn runs(&self) -> usize {
        self.0.len()
    }
}

/// The free pieces of one heap, by index (the lowest first): what of it a
/// piece size has not given out.
#[derive(Debug)]
pub(crate) struct Slots {
    free: std::collections::BTreeSet<u32>,
    count: u32,
}

impl Slots {
    /// `count` pieces, all free.
    pub(crate) fn new(count: u32) -> Slots {
        Slots { free: (0..count).collect(), count }
    }

    /// The lowest free piece.
    pub(crate) fn take(&mut self) -> Option<u32> {
        self.free.pop_first()
    }

    /// Piece `i` free again (a piece given twice, or past the end, is passed
    /// over).
    pub(crate) fn give(&mut self, i: u32) {
        if i < self.count {
            self.free.insert(i);
        }
    }

    pub(crate) fn all_free(&self) -> bool {
        self.free.len() as u32 == self.count
    }

    pub(crate) fn any_free(&self) -> bool {
        !self.free.is_empty()
    }
}

/// One heap and its pieces.
struct Heap {
    heap: ID3D12Heap,
    slots: Slots,
}

// SAFETY: a heap of the device, named only in queue and device calls,
// which any thread may make; its slots are plain numbers behind `HEAPS`'s lock.
unsafe impl Send for Heap {}

/// The heaps by piece size (bytes), each by place: a place is empty after
/// its heap went back (a piece names its heap by place).
static HEAPS: Mutex<BTreeMap<u64, Vec<Option<Heap>>>> = Mutex::new(BTreeMap::new());

fn heaps() -> std::sync::MutexGuard<'static, BTreeMap<u64, Vec<Option<Heap>>>> {
    HEAPS.lock().unwrap_or_else(|e| e.into_inner())
}

/// The bytes of the heaps alive, and of their pieces given out.
static HEAP_TOTAL: AtomicU64 = AtomicU64::new(0);
static GIVEN: AtomicU64 = AtomicU64::new(0);
/// Heaps made and let go since the start; pieces refused (no heap could be made).
static MADE: AtomicU64 = AtomicU64::new(0);
static LET_GO: AtomicU64 = AtomicU64::new(0);
static REFUSED: AtomicU64 = AtomicU64::new(0);

/// The bytes of the heaps alive (the card's memory they hold).
pub(crate) fn heap_bytes() -> u64 {
    HEAP_TOTAL.load(Ordering::Relaxed)
}

/// The bytes of the pieces given out of them.
pub(crate) fn given_bytes() -> u64 {
    GIVEN.load(Ordering::Relaxed)
}

/// Heaps made, let go, pieces refused, since the start.
pub(crate) fn heap_counts() -> [u64; 3] {
    [MADE.load(Ordering::Relaxed), LET_GO.load(Ordering::Relaxed), REFUSED.load(Ordering::Relaxed)]
}

/// A piece of a heap: `bytes` of it (whole tiles) from `tile`. Back in its
/// heap when dropped; dropped only once nothing maps it any more (the
/// unmapping sent and the submissions then running finished,
/// `crate::host::retire`).
pub(crate) struct Piece {
    heap: ID3D12Heap,
    bytes: u64,
    place: usize,
    index: u32,
}

// SAFETY: as `Heap`.
unsafe impl Send for Piece {}
// SAFETY: as above.
unsafe impl Sync for Piece {}

impl Piece {
    pub(crate) fn heap(&self) -> &ID3D12Heap {
        &self.heap
    }

    /// Its first tile in its heap.
    pub(crate) fn tile(&self) -> u32 {
        (u64::from(self.index) * self.bytes / TILE) as u32
    }
}

impl Drop for Piece {
    fn drop(&mut self) {
        give_back(self.bytes, self.place, self.index);
    }
}

/// A piece of `bytes` (whole tiles, at most [`HEAP_BYTES`]) of a heap of
/// pieces of that size: the lowest free one of the first heap that has one,
/// else of a new heap. `None` (counted, said once) where no heap can be made.
pub(crate) fn take(device: &ID3D12Device, bytes: u64) -> Option<Piece> {
    if bytes == 0 || !bytes.is_multiple_of(TILE) || bytes > HEAP_BYTES {
        return None;
    }
    let mut all = heaps();
    let list = all.entry(bytes).or_default();
    let place = match list.iter().position(|h| h.as_ref().is_some_and(|h| h.slots.any_free())) {
        Some(place) => place,
        None => {
            let Some(heap) = make_heap(device) else {
                REFUSED.fetch_add(1, Ordering::Relaxed);
                return None;
            };
            let fresh = Heap { heap, slots: Slots::new((HEAP_BYTES / bytes) as u32) };
            match list.iter().position(Option::is_none) {
                Some(place) => {
                    list[place] = Some(fresh);
                    place
                }
                None => {
                    list.push(Some(fresh));
                    list.len() - 1
                }
            }
        }
    };
    let h = list[place].as_mut()?;
    let index = h.slots.take()?;
    GIVEN.fetch_add(bytes, Ordering::Relaxed);
    Some(Piece { heap: h.heap.clone(), bytes, place, index })
}

/// A buffer-only heap of [`HEAP_BYTES`] on the card, at the high residency
/// priority, noted in the ledger. `None` (said once) where it cannot be made.
fn make_heap(device: &ID3D12Device) -> Option<ID3D12Heap> {
    let desc = D3D12_HEAP_DESC {
        SizeInBytes: HEAP_BYTES,
        Properties: D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
        Alignment: 0,
        Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS,
    };
    let mut made: Option<ID3D12Heap> = None;
    // SAFETY: plain creation; the out pointer is ours.
    if let Err(e) = unsafe { device.CreateHeap::<ID3D12Heap>(&raw const desc, &raw mut made) } {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::warn!(error = %e, "host ray tracing: no heap for structure memory could be made; what would use it is refused (said once)");
        });
        return None;
    }
    let heap = made?;
    crate::vram::keep_first(device, &heap);
    static SLOT: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    crate::ledger::note(&heap, crate::ledger::slot_in(&SLOT, "host ray tracing: heaps of structure memory", true), HEAP_BYTES, || {
        "a heap of ray tracing structure memory".into()
    });
    crate::host::name(&heap, || "host ray tracing: a heap of structure memory".into());
    HEAP_TOTAL.fetch_add(HEAP_BYTES, Ordering::Relaxed);
    MADE.fetch_add(1, Ordering::Relaxed);
    Some(heap)
}

/// Piece `index` of the heap at `place` of size `bytes` free again. A heap
/// with every piece free goes, unless it is the only one of its size.
fn give_back(bytes: u64, place: usize, index: u32) {
    let gone = {
        let mut all = heaps();
        let Some(list) = all.get_mut(&bytes) else { return };
        let Some(Some(h)) = list.get_mut(place) else { return };
        h.slots.give(index);
        GIVEN.fetch_sub(bytes, Ordering::Relaxed);
        if h.slots.all_free() && list.iter().flatten().count() > 1 {
            list[place].take()
        } else {
            None
        }
    };
    if let Some(h) = gone {
        HEAP_TOTAL.fetch_sub(HEAP_BYTES, Ordering::Relaxed);
        LET_GO.fetch_add(1, Ordering::Relaxed);
        // (nothing maps it: every piece came back after its unmapping ran)
        drop(h.heap);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_are_taken_first_fit_and_joined_when_given() {
        let mut r = Runs::new(100);
        assert_eq!(r.take(30), Some(0));
        assert_eq!(r.take(30), Some(30));
        assert_eq!(r.take(50), None);
        assert_eq!(r.take(40), Some(60));
        assert_eq!(r.free(), 0);
        r.give(30, 30);
        r.give(0, 30);
        assert_eq!(r.runs(), 1, "touching runs are one");
        assert_eq!(r.take(60), Some(0));
        r.give(0, 60);
        r.give(60, 40);
        assert_eq!((r.free(), r.runs()), (100, 1));
        assert_eq!(r.take(0), None);
        assert_eq!(Runs::new(0).take(1), None);
    }

    #[test]
    fn slots_give_the_lowest_and_know_when_all_are_back() {
        let mut s = Slots::new(3);
        assert_eq!((s.take(), s.take()), (Some(0), Some(1)));
        s.give(0);
        assert_eq!(s.take(), Some(0));
        assert_eq!(s.take(), Some(2));
        assert_eq!(s.take(), None);
        assert!(!s.any_free());
        for i in [2, 0, 1, 7] {
            s.give(i);
        }
        assert!(s.all_free());
    }

    #[test]
    fn a_heap_holds_whole_pieces_of_each_size() {
        assert_eq!(HEAP_BYTES / super::super::sparse::BLOCK_CHUNK, 512);
        assert_eq!(HEAP_BYTES / super::super::sparse::POOL_CHUNK, 32);
        assert!(HEAP_BYTES.is_multiple_of(TILE));
    }
}
