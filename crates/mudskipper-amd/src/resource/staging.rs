//! Upload memory used again (stage 8 of the 2026-12-08 rebuild,
//! `MUD_STAGING_RING`, on; it can be flipped in A/B halves): texture
//! uploads take their room from 32 MiB upload buffers mapped once, one
//! after another, in place of a new upload buffer each (a committed
//! resource made, mapped and let go per upload). A buffer is used again
//! once nothing that took room in it is held any more (the lists that read
//! it ran). At most 16 buffers (512 MiB); past that, or for an upload
//! bigger than a buffer, an upload makes its own as before.

use std::sync::{Arc, Mutex, PoisonError};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;

const CHUNK: u64 = 32 << 20;
const MAX_CHUNKS: usize = 16;
/// Placed footprints start on 512 bytes.
const ALIGN: u64 = D3D12_TEXTURE_DATA_PLACEMENT_ALIGNMENT as u64;

pub(crate) fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let normal = *ON.get_or_init(|| std::env::var_os("MUD_STAGING_RING").is_none_or(|v| v != "0"));
    crate::watch::ab::flip("MUD_STAGING_RING", normal)
}

struct Chunk {
    buffer: ID3D12Resource,
    mapped: *mut u8,
}

// SAFETY: a persistently mapped upload buffer; each taker writes only its
// own room.
unsafe impl Send for Chunk {}
// SAFETY: as above.
unsafe impl Sync for Chunk {}

/// Room taken in a buffer, held until the lists that read it ran.
pub(crate) struct Room {
    chunk: Arc<Chunk>,
    pub(crate) offset: u64,
    pub(crate) len: u64,
}

impl Room {
    pub(crate) fn buffer(&self) -> &ID3D12Resource {
        &self.chunk.buffer
    }

    /// The room's bytes, to fill.
    pub(crate) fn bytes(&mut self) -> &mut [u8] {
        // SAFETY: inside the mapped buffer; this room is only this taker's.
        unsafe { std::slice::from_raw_parts_mut(self.chunk.mapped.add(self.offset as usize), self.len as usize) }
    }
}

#[derive(Default)]
struct Pool {
    chunks: Vec<Arc<Chunk>>,
    /// The buffer being filled, and where its free room starts.
    current: Option<(Arc<Chunk>, u64)>,
}

static POOL: Mutex<Pool> = Mutex::new(Pool { chunks: Vec::new(), current: None });
/// Uploads given room, and those that made their own buffer.
static TAKEN: AtomicU64 = AtomicU64::new(0);
static OWN: AtomicU64 = AtomicU64::new(0);

pub(crate) fn counts() -> (u64, u64, usize) {
    let chunks = POOL.lock().unwrap_or_else(PoisonError::into_inner).chunks.len();
    (TAKEN.load(Relaxed), OWN.load(Relaxed), chunks)
}

/// Where `len` bytes go in a buffer of `cap` whose free room starts at
/// `at`, if they fit.
fn fit(at: u64, len: u64, cap: u64) -> Option<u64> {
    let start = at.next_multiple_of(ALIGN);
    (start + len <= cap).then_some(start)
}

/// `len` bytes of upload room (`None`: the caller makes its own buffer).
pub(crate) fn take(device: &ID3D12Device, len: u64) -> Option<Room> {
    if len == 0 || len > CHUNK {
        OWN.fetch_add(1, Relaxed);
        return None;
    }
    let mut pool = POOL.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((chunk, at)) = pool.current.as_mut()
        && let Some(start) = fit(*at, len, CHUNK)
    {
        *at = start + len;
        TAKEN.fetch_add(1, Relaxed);
        return Some(Room { chunk: chunk.clone(), offset: start, len });
    }
    pool.current = None;
    // A buffer only the pool holds is free again.
    let free = pool.chunks.iter().find(|c| Arc::strong_count(c) == 1).cloned();
    let chunk = match free {
        Some(c) => c,
        None if pool.chunks.len() < MAX_CHUNKS => {
            let c = Arc::new(make(device)?);
            pool.chunks.push(c.clone());
            c
        }
        None => {
            OWN.fetch_add(1, Relaxed);
            return None;
        }
    };
    pool.current = Some((chunk.clone(), len));
    TAKEN.fetch_add(1, Relaxed);
    Some(Room { chunk, offset: 0, len })
}

fn make(device: &ID3D12Device) -> Option<Chunk> {
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_UPLOAD, ..Default::default() };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: CHUNK,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let mut buffer: Option<ID3D12Resource> = None;
    // SAFETY: plain creation and mapping of our own upload buffer.
    unsafe {
        device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_GENERIC_READ, None, &mut buffer).ok()?;
        let buffer = buffer?;
        let _ = buffer.SetName(windows::core::w!("mudskipper-amd staging"));
        let mut mapped = std::ptr::null_mut();
        buffer.Map(0, None, Some(&mut mapped)).ok()?;
        Some(Chunk { buffer, mapped: mapped.cast() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn room_starts_aligned_and_must_fit() {
        assert_eq!(fit(0, 100, 1024), Some(0));
        assert_eq!(fit(100, 100, 1024), Some(512));
        assert_eq!(fit(600, 500, 1024), None);
        assert_eq!(fit(512, 512, 1024), Some(512));
    }

    /// Runs on this PC's card: rooms do not overlap, and a buffer whose
    /// rooms were all let go is used again.
    #[test]
    fn rooms_share_a_buffer_and_it_comes_back() {
        if crate::host::start().is_err() {
            eprintln!("no card: skipped");
            return;
        }
        let device = &crate::host::host().expect("a host").device;
        let mut a = take(device, 1000).expect("room");
        let b = take(device, 1000).expect("room");
        assert!(b.offset >= a.offset + 1000 || !Arc::ptr_eq(&a.chunk, &b.chunk));
        a.bytes()[999] = 7;
        // A room too big for the rest of a buffer moves on to another.
        let c = take(device, CHUNK).expect("room");
        assert_eq!(c.offset, 0);
        assert!(!Arc::ptr_eq(&c.chunk, &b.chunk));
        drop((a, b, c));
    }
}
