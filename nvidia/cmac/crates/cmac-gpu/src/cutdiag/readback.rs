//! `CMAC_CUT_DIAG`'s read-backs: a copy of a range of a host buffer into a buffer the CPU reads,
//! recorded on a list ([`copy`]), read once the list's submission has run (`crate::host::retire`
//! from the list's submission step, as `crate::rt`'s compacted sizes are) on a thread of its own
//! (`cut-diag`), which hands the bytes to the caller's `done`.
//!
//! The readback buffers are kept by size (powers of two from 64 KiB) and used again. At most
//! [`MOST_IN_FLIGHT`] copies and [`MOST_BYTES`] bytes are out at once; a copy past them is not
//! recorded and counted ([`refused`]). A list reset without its submission drops its copies
//! unread. The copy is a command of the list's: with a wait before it where the caller asks
//! (what the card wrote before, `crate::barriers::Wait::Dump`'s), so timings taken in the same
//! flight carry it. It changes nothing the card draws.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, OnceLock};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_BUFFER,
    D3D12_RESOURCE_STATE_COPY_DEST, D3D12_TEXTURE_LAYOUT_ROW_MAJOR, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;

/// Most copies out at once.
pub(crate) const MOST_IN_FLIGHT: u64 = 256;
/// Most bytes out at once.
pub(crate) const MOST_BYTES: u64 = 256 << 20;
/// The smallest buffer.
const SMALLEST: u64 = 64 << 10;

static IN_FLIGHT: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
static REFUSED: AtomicU64 = AtomicU64::new(0);

/// Copies not recorded since the last ask (too many out, or no buffer).
pub(crate) fn refused() -> u64 {
    REFUSED.swap(0, Relaxed)
}

/// The size of buffer that holds `len` bytes.
pub(crate) fn class(len: u64) -> u64 {
    len.max(SMALLEST).next_power_of_two()
}

/// Spare buffers by size.
static SPARE: Mutex<Vec<(u64, ID3D12Resource)>> = Mutex::new(Vec::new());

fn take(size: u64) -> Option<ID3D12Resource> {
    {
        let mut spare = SPARE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(i) = spare.iter().position(|(s, _)| *s == size) {
            return Some(spare.swap_remove(i).1);
        }
    }
    let host = crate::host::host_if_initialized()?;
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() };
    let mut buffer: Option<ID3D12Resource> = None;
    // SAFETY: plain creation.
    let made = unsafe {
        host.device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut buffer)
    };
    let buffer = buffer.filter(|_| made.is_ok())?;
    crate::hostmem::committed(crate::hostmem::Pool::Diagnostics, &heap, &buffer);
    Some(buffer)
}

type Done = Box<dyn FnOnce(&[u8]) + Send>;

/// A copy out: its buffer, the bytes, what to do with them.
struct Pending {
    buffer: ID3D12Resource,
    size: u64,
    len: u64,
    done: Mutex<Option<Done>>,
}

// SAFETY: D3D12 resources are free-threaded; `done` is behind its lock.
unsafe impl Send for Pending {}
// SAFETY: as above.
unsafe impl Sync for Pending {}

/// Most spare buffers kept.
const MOST_SPARE: usize = 64;

/// Dropped once neither the list's submission step nor the reading thread holds it: the list was
/// reset, so its copy has run or never will; the buffer goes back to the spares.
impl Drop for Pending {
    fn drop(&mut self) {
        IN_FLIGHT[0].fetch_sub(1, Relaxed);
        IN_FLIGHT[1].fetch_sub(self.size, Relaxed);
        let mut spare = SPARE.lock().unwrap_or_else(|e| e.into_inner());
        if spare.len() < MOST_SPARE {
            spare.push((self.size, self.buffer.clone()));
        }
    }
}

/// Dropped by `crate::host::retire` once the copy's submission has run: the copy goes to the
/// reading thread.
struct Landed(Arc<Pending>);

impl Drop for Landed {
    fn drop(&mut self) {
        if let Some(tx) = reader() {
            let _ = tx.lock().unwrap_or_else(|e| e.into_inner()).send(self.0.clone());
        }
    }
}

/// The reading thread's channel, made at the first copy.
fn reader() -> Option<&'static Mutex<Sender<Arc<Pending>>>> {
    static TX: OnceLock<Option<Mutex<Sender<Arc<Pending>>>>> = OnceLock::new();
    TX.get_or_init(|| {
        let (tx, rx) = channel::<Arc<Pending>>();
        let spawned = std::thread::Builder::new().name("cut-diag".into()).spawn(move || {
            for p in rx {
                read(&p);
            }
        });
        spawned.ok().map(|_| Mutex::new(tx))
    })
    .as_ref()
}

fn read(p: &Pending) {
    let Some(done) = p.done.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
    let mut data = std::ptr::null_mut();
    // SAFETY: the copy's submission has run; the mapping spans the bytes copied.
    unsafe {
        if p.buffer.Map(0, None, Some(&mut data)).is_err() || data.is_null() {
            return;
        }
        done(std::slice::from_raw_parts(data.cast::<u8>(), p.len as usize));
        p.buffer.Unmap(0, None);
    }
}

/// Records on `list` a copy of `len` bytes of `source` from `offset` (with `wait`, a wait for what
/// the card wrote before it first), and calls `done` with them once the list's submission has run.
/// False, counted, where none was recorded.
pub(crate) fn copy(
    list: &crate::host::HostList,
    source: &ID3D12Resource,
    offset: u64,
    len: u64,
    wait: bool,
    done: impl FnOnce(&[u8]) + Send + 'static,
) -> bool {
    let size = class(len);
    let busy = IN_FLIGHT[0].load(Relaxed) >= MOST_IN_FLIGHT || IN_FLIGHT[1].load(Relaxed) + size > MOST_BYTES;
    if len == 0 || busy || reader().is_none() {
        REFUSED.fetch_add(1, Relaxed);
        return false;
    }
    let Some(buffer) = take(size) else {
        REFUSED.fetch_add(1, Relaxed);
        return false;
    };
    IN_FLIGHT[0].fetch_add(1, Relaxed);
    IN_FLIGHT[1].fetch_add(size, Relaxed);
    if wait {
        crate::barriers::wait(list, crate::barriers::Wait::CutDiag);
    }
    // SAFETY: an open list; both buffers live (the list holds the source; the pending copy its
    // own), the range inside the source (the caller's) and the readback buffer (`class`).
    unsafe { list.list.CopyBufferRegion(&buffer, 0, source, offset, len) };
    // (The source's next writer waits for the copy's read.)
    crate::barriers::wait(list, crate::barriers::Wait::CopyAfter);
    let pending = Arc::new(Pending { buffer, size, len, done: Mutex::new(Some(Box::new(done))) });
    list.defer_host(move || crate::host::retire(Landed(pending.clone())));
    true
}

/// A 64-bit checksum of `bytes` (not cryptographic: equal bytes, equal sums; a change is caught
/// but for one chance in 2^64).
pub(crate) fn checksum(bytes: &[u8]) -> u64 {
    const K: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut h = 0xCBF2_9CE4_8422_2325u64 ^ bytes.len() as u64;
    let mut words = bytes.chunks_exact(8);
    for w in &mut words {
        let v = u64::from_le_bytes(w.try_into().unwrap_or_default());
        h = (h ^ v).wrapping_mul(K).rotate_left(29);
    }
    for &b in words.remainder() {
        h = (h ^ u64::from(b)).wrapping_mul(K).rotate_left(29);
    }
    h ^ (h >> 31)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buffers_come_in_powers_of_two() {
        assert_eq!(class(1), SMALLEST);
        assert_eq!(class(SMALLEST + 1), SMALLEST * 2);
        assert_eq!(class(3 << 20), 4 << 20);
    }

    #[test]
    fn checksums_tell_bytes_apart() {
        let a = vec![7u8; 4099];
        let mut b = a.clone();
        assert_eq!(checksum(&a), checksum(&b));
        b[4098] = 8;
        assert_ne!(checksum(&a), checksum(&b));
        b[4098] = 7;
        b[3] = 0;
        assert_ne!(checksum(&a), checksum(&b));
        assert_ne!(checksum(&[]), checksum(&[0]));
        assert_ne!(checksum(&[0; 8]), checksum(&[0; 16]));
    }
}
