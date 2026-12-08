//! Blocks of card memory that textures the title fills are cut from
//! (`MUD_TEXTURE_BLOCKS`, on; `=0`: each texture its own allocation).
//!
//! On an RX 7900 XTX an allocation takes some 0.3 ms whatever its size
//! (old engine, `pool.rs`), and a world asks for thousands of textures as it
//! streams in. A block is 32 MiB ("blocks of 64 MiB held 1,564 MB of holes
//! in 3,968 MB"); a piece is cut from the fullest block it fits in, and one
//! empty block is kept made ahead, so the memory a new texture lands in was
//! mapped on the card well before any list can read it.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use windows::Win32::Graphics::Direct3D12::*;

const BLOCK: u64 = 32 << 20;
/// The largest piece cut from a block; bigger textures get their own.
const LARGEST: u64 = 8 << 20;
/// Empty blocks kept for the next textures.
const SPARE: usize = 2;

pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_TEXTURE_BLOCKS").is_none_or(|v| v != "0"))
}

struct Block {
    heap: ID3D12Heap,
    /// Free ranges: offset → length.
    free: Mutex<BTreeMap<u64, u64>>,
    used: AtomicU64,
}
// SAFETY: D3D12 heaps are free-threaded; the rest is locked or atomic.
unsafe impl Send for Block {}
// SAFETY: as above.
unsafe impl Sync for Block {}

/// A texture's range of a block, given back when dropped (after its
/// resource: the texture's side lingers until lists that named it ran).
pub(crate) struct Piece {
    block: Arc<Block>,
    offset: u64,
    len: u64,
}

static BLOCKS: Mutex<Vec<Arc<Block>>> = Mutex::new(Vec::new());
static PIECES: AtomicU64 = AtomicU64::new(0);

impl Block {
    fn new(device: &ID3D12Device) -> Option<Arc<Block>> {
        let desc = D3D12_HEAP_DESC {
            SizeInBytes: BLOCK,
            Properties: D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
            Alignment: u64::from(D3D12_DEFAULT_RESOURCE_PLACEMENT_ALIGNMENT),
            Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_NON_RT_DS_TEXTURES,
        };
        let mut heap: Option<ID3D12Heap> = None;
        // SAFETY: plain creation on a live device.
        unsafe { device.CreateHeap(&desc, &mut heap) }.ok()?;
        Some(Arc::new(Block { heap: heap?, free: Mutex::new(BTreeMap::from([(0, BLOCK)])), used: AtomicU64::new(0) }))
    }

    /// `len` bytes on `align`, first fit.
    fn cut(&self, len: u64, align: u64) -> Option<u64> {
        let at = cut_range(&mut self.free.lock().unwrap_or_else(PoisonError::into_inner), len, align)?;
        self.used.fetch_add(len, Relaxed);
        Some(at)
    }

    fn give_back(&self, offset: u64, len: u64) {
        join_range(&mut self.free.lock().unwrap_or_else(PoisonError::into_inner), offset, len);
        self.used.fetch_sub(len, Relaxed);
    }
}

/// Takes `len` bytes on `align` from the first free range they fit in.
fn cut_range(free: &mut BTreeMap<u64, u64>, len: u64, align: u64) -> Option<u64> {
    let (&start, &size) = free.iter().find(|&(&o, &l)| o.next_multiple_of(align) + len <= o + l)?;
    let at = start.next_multiple_of(align);
    free.remove(&start);
    if at > start {
        free.insert(start, at - start);
    }
    if at + len < start + size {
        free.insert(at + len, start + size - at - len);
    }
    Some(at)
}

/// Gives `[offset, offset + len)` back, joined with free neighbours.
fn join_range(free: &mut BTreeMap<u64, u64>, offset: u64, len: u64) {
    let (mut start, mut end) = (offset, offset + len);
    if let Some((&o, &l)) = free.range(..offset).next_back()
        && o + l == offset
    {
        free.remove(&o);
        start = o;
    }
    if let Some(&l) = free.get(&end) {
        free.remove(&end);
        end += l;
    }
    free.insert(start, end - start);
}

impl Drop for Piece {
    fn drop(&mut self) {
        self.block.give_back(self.offset, self.len);
        PIECES.fetch_sub(1, Relaxed);
        // Empty blocks past the spares go.
        let mut blocks = BLOCKS.lock().unwrap_or_else(PoisonError::into_inner);
        let empty = blocks.iter().filter(|b| b.used.load(Relaxed) == 0).count();
        if empty > SPARE && self.block.used.load(Relaxed) == 0 {
            blocks.retain(|b| !Arc::ptr_eq(b, &self.block));
        }
    }
}

/// A texture of `desc` in `state`, placed in a block; none where it does not
/// fit one (or blocks are off).
pub(crate) fn place(device: &ID3D12Device, desc: &D3D12_RESOURCE_DESC, state: D3D12_RESOURCE_STATES) -> Option<(ID3D12Resource, Piece)> {
    if !on() {
        return None;
    }
    // Small textures may sit on 4 KiB; the card says whether this one can.
    let mut d = *desc;
    d.Alignment = u64::from(D3D12_SMALL_RESOURCE_PLACEMENT_ALIGNMENT);
    // SAFETY: plain queries.
    let mut info = unsafe { device.GetResourceAllocationInfo(0, &[d]) };
    if info.Alignment != d.Alignment || info.SizeInBytes == u64::MAX {
        d.Alignment = 0;
        // SAFETY: as above.
        info = unsafe { device.GetResourceAllocationInfo(0, &[d]) };
    }
    if info.SizeInBytes == u64::MAX || info.SizeInBytes > LARGEST {
        return None;
    }
    let (len, align) = (info.SizeInBytes, info.Alignment.max(4096));
    let (block, offset) = cut(device, len, align)?;
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: a range of our heap no live resource uses.
    if unsafe { device.CreatePlacedResource(&block.heap, offset, &d, state, None, &mut made) }.is_err() {
        block.give_back(offset, len);
        return None;
    }
    PIECES.fetch_add(1, Relaxed);
    Some((made?, Piece { block, offset, len }))
}

fn cut(device: &ID3D12Device, len: u64, align: u64) -> Option<(Arc<Block>, u64)> {
    let mut blocks = BLOCKS.lock().unwrap_or_else(PoisonError::into_inner);
    // Fullest first: empty blocks stay empty for as long as they can.
    let mut order: Vec<&Arc<Block>> = blocks.iter().collect();
    order.sort_by_key(|b| std::cmp::Reverse(b.used.load(Relaxed)));
    let found = order.into_iter().find_map(|b| b.cut(len, align).map(|o| (b.clone(), o)));
    let found = match found {
        Some(f) => f,
        None => {
            let b = Block::new(device)?;
            blocks.push(b.clone());
            let o = b.cut(len, align)?;
            (b, o)
        }
    };
    // One empty block made ahead: the next piece lands in memory the card
    // has had mapped for a while.
    if !blocks.iter().any(|b| b.used.load(Relaxed) == 0)
        && let Some(b) = Block::new(device)
    {
        blocks.push(b);
    }
    Some(found)
}

/// Blocks, their bytes in use, and pieces, for the memory line.
pub(crate) fn counts() -> (usize, u64, u64) {
    let blocks = BLOCKS.lock().unwrap_or_else(PoisonError::into_inner);
    (blocks.len(), blocks.iter().map(|b| b.used.load(Relaxed)).sum(), PIECES.load(Relaxed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_cut_and_join_back() {
        let mut free = BTreeMap::from([(0u64, 1u64 << 20)]);
        assert_eq!(cut_range(&mut free, 4096, 4096), Some(0));
        assert_eq!(cut_range(&mut free, 65536, 65536), Some(65536));
        assert_eq!(free.get(&4096), Some(&(65536 - 4096)), "the hole before the aligned piece stays free");
        assert_eq!(cut_range(&mut free, 2 << 20, 4096), None, "too big for what is left");
        join_range(&mut free, 65536, 65536);
        join_range(&mut free, 0, 4096);
        assert_eq!(free.len(), 1, "everything joined back into one range");
        assert_eq!(free.get(&0), Some(&(1 << 20)));
    }
}
