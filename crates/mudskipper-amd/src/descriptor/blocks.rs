//! Aligned blocks for constant views the host cannot point at in place
//! (`MUD_CBV_BLOCKS`, on; `=0` off).
//!
//! A host constant buffer view must start on 256 bytes. The title's may
//! start on 16, so a view whose host copy address is not on 256 bytes gets a
//! block of upload memory that is, and each list that reads the slot copies
//! the constants into the block when it is sent. The old engine remade such
//! a draw's whole table per draw instead; a block per slot keeps the table
//! (and index-picked reads of the slot) as the title wrote it.
//!
//! Blocks come in nine sizes, 256 bytes to 64 KiB, cut from 4 MiB chunks; a
//! block given back is kept for the next of its size.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_UNKNOWN;

use crate::copies::Copy;

const CHUNK: u64 = 4 << 20;
const CLASSES: usize = 9;

/// Whether constant views not on 256 bytes get blocks.
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_CBV_BLOCKS").is_none_or(|v| v != "0"))
}

struct Chunk {
    /// Kept for the mapping's life.
    #[allow(dead_code)]
    resource: ID3D12Resource,
    gpu: u64,
    mapped: usize,
}
// SAFETY: D3D12 resources are free-threaded; the mapping is persistent and
// each block's bytes are written by one list's submission at a time.
unsafe impl Send for Chunk {}
// SAFETY: as above.
unsafe impl Sync for Chunk {}

/// One block: 256 << class bytes at `offset` in its chunk.
pub(crate) struct Block {
    chunk: Arc<Chunk>,
    offset: u64,
    class: usize,
}

struct Pool {
    free: [Vec<(Arc<Chunk>, u64)>; CLASSES],
    tail: Option<(Arc<Chunk>, u64)>,
}

static POOL: Mutex<Pool> = Mutex::new(Pool { free: [const { Vec::new() }; CLASSES], tail: None });
static CHUNK_BYTES: AtomicU64 = AtomicU64::new(0);
static IN_USE: AtomicU64 = AtomicU64::new(0);

/// The size class of `len` bytes (none past 64 KiB).
fn class_of(len: u64) -> Option<usize> {
    let size = len.max(256).next_power_of_two();
    (size <= 65536).then(|| (size.trailing_zeros() - 8) as usize)
}

/// A block of at least `len` bytes, on 256 bytes.
pub(crate) fn take(len: u64) -> Option<Arc<Block>> {
    let class = class_of(len)?;
    let size = 256u64 << class;
    let mut pool = POOL.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((chunk, offset)) = pool.free[class].pop() {
        IN_USE.fetch_add(1, Relaxed);
        return Some(Arc::new(Block { chunk, offset, class }));
    }
    if pool.tail.as_ref().is_none_or(|(_, used)| used + size > CHUNK) {
        // What is left of the old tail goes to the free lists: small blocks
        // up to the next 64 KiB line, then whole 64 KiB blocks.
        if let Some((chunk, mut used)) = pool.tail.take() {
            for c in 0..CLASSES - 1 {
                let s = 256u64 << c;
                if (used / s) % 2 == 1 && used + s <= CHUNK {
                    pool.free[c].push((chunk.clone(), used));
                    used += s;
                }
            }
            while used + 65536 <= CHUNK {
                pool.free[CLASSES - 1].push((chunk.clone(), used));
                used += 65536;
            }
        }
        pool.tail = Some((Arc::new(new_chunk()?), 0));
    }
    let (chunk, used) = pool.tail.as_mut()?;
    let offset = *used;
    *used += size;
    IN_USE.fetch_add(1, Relaxed);
    Some(Arc::new(Block { chunk: chunk.clone(), offset, class }))
}

fn new_chunk() -> Option<Chunk> {
    let device = &crate::host::host()?.device;
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: CHUNK,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_UNKNOWN,
        SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: plain creation on a live device.
    unsafe {
        device.CreateCommittedResource(
            &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_UPLOAD, ..Default::default() },
            D3D12_HEAP_FLAG_NONE,
            &desc,
            D3D12_RESOURCE_STATE_GENERIC_READ,
            None,
            &mut made,
        )
    }
    .ok()?;
    let resource = made?;
    let mut mapped = std::ptr::null_mut();
    // SAFETY: mapped once for its life.
    unsafe { resource.Map(0, None, Some(&mut mapped)) }.ok()?;
    // SAFETY: a plain query.
    let gpu = unsafe { resource.GetGPUVirtualAddress() };
    CHUNK_BYTES.fetch_add(CHUNK, Relaxed);
    Some(Chunk { resource, gpu, mapped: mapped as usize })
}

impl Block {
    /// The block's card address (on 256 bytes).
    pub(crate) fn gpu(&self) -> u64 {
        self.chunk.gpu + self.offset
    }

    /// The block's bytes.
    pub(crate) fn size(&self) -> u64 {
        256 << self.class
    }

    /// Copies `len` bytes of `copy` from title address `at` into the block
    /// (the rest of the block is left as it was).
    pub(crate) fn fill(&self, copy: &Copy, at: u64, len: u64) {
        let len = len.min(self.size()) as usize;
        // SAFETY: our chunk's mapping, `len` bytes of this block.
        let dst = unsafe { std::slice::from_raw_parts_mut((self.chunk.mapped as *mut u8).add(self.offset as usize), len) };
        copy.read_into(at, dst);
    }
}

impl Drop for Block {
    fn drop(&mut self) {
        IN_USE.fetch_sub(1, Relaxed);
        POOL.lock().unwrap_or_else(PoisonError::into_inner).free[self.class].push((self.chunk.clone(), self.offset));
    }
}

/// Blocks in use and chunk bytes made, for the memory line.
pub(crate) fn counts() -> (u64, u64) {
    (IN_USE.load(Relaxed), CHUNK_BYTES.load(Relaxed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_fall_in_their_classes() {
        assert_eq!(class_of(1), Some(0));
        assert_eq!(class_of(256), Some(0));
        assert_eq!(class_of(257), Some(1));
        assert_eq!(class_of(65536), Some(8));
        assert_eq!(class_of(65537), None);
    }
}
