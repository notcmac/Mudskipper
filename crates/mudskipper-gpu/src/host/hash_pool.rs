//! The compare's hash buffers cut from shared buffers
//! (`MUD_HASH_POOL`; on by default since 2026-12-13 (the user's fast drive
//! with the memory set: no collapse; the user: make what we have right now
//! default); `0` or `off` turns it off; read once, since a copy keeps the
//! buffer it was given), 2026-12-12.
//!
//! A title buffer's copy in the card's memory whose shader writes are
//! declared gets a buffer of 128-bit hashes of its 64 KiB pieces, written by
//! the pass that sends it up and read by the compare after the lists
//! (`super::card_plan`, `crate::shadow::card_hash_bytes`: 16 bytes a piece,
//! two more). Each was a committed buffer of its own, and the card gives
//! every committed buffer 64 KiB at least: in the traffic drive of the
//! memory review (2026-12-11) 2,949 of them held 184 MB for some 9 MB of
//! hashes (`crate::vram`'s "the compare's hash buffers").
//!
//! With the switch a hash buffer of up to [`LARGEST`] bytes is a slot of a
//! shared buffer of [`CHUNK`] bytes (a power of two of bytes from 256, the
//! slots of one size in chunks of their own): the compare binds it by its
//! address (a root view), so a slot is all it needs. A slot goes back to its
//! size's free slots when the copy goes (dropped once nothing runs that
//! names it: the copy is retired, `crate::host::retire`). Larger ones keep a
//! buffer of their own.
//!
//! One buffer read and written by lists on two queues at once: buffers are
//! always simultaneous-access, and the slots of two copies never overlap.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::ID3D12Resource;

/// Bytes of a shared buffer.
const CHUNK: u64 = 1 << 20;
/// The smallest slot, and the largest hash buffer cut from a shared one.
const LEAST: u64 = 256;
const LARGEST: u64 = 64 << 10;

/// Whether hash buffers are cut from shared ones (read once).
pub(crate) fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        // (on by default since 2026-12-13 (the user's fast drive with the memory set: no collapse; the user: make what we have right now default); `0` or `off` turns it off.)
        let on = on_of(std::env::var("MUD_HASH_POOL").ok().as_deref());
        if on {
            tracing::info!("the compare's hash buffers are slots of shared buffers of 1 MiB (MUD_HASH_POOL)");
        }
        on
    })
}

/// [`on`] for the variable's text: on unless `0` or `off`. Pure.
fn on_of(value: Option<&str>) -> bool {
    crate::switch::on_unless_off(value)
}

/// A copy's hash buffer: a buffer of its own, or a slot of a shared one.
pub(crate) struct HashBuf {
    buffer: ID3D12Resource,
    offset: u64,
    /// The slot's size class ([`class_of`]); `None`: a buffer of its own.
    class: Option<usize>,
}

impl HashBuf {
    /// A buffer of its own.
    pub(crate) fn own(buffer: ID3D12Resource) -> HashBuf {
        HashBuf { buffer, offset: 0, class: None }
    }

    /// Where it lies for the card (a root view's address).
    pub(crate) fn gpu(&self) -> u64 {
        // SAFETY: a plain query of a live buffer.
        unsafe { self.buffer.GetGPUVirtualAddress() + self.offset }
    }
}

impl Drop for HashBuf {
    fn drop(&mut self) {
        if let Some(class) = self.class {
            let mut pool = POOL.lock().unwrap_or_else(|e| e.into_inner());
            pool.free[class].push((self.buffer.clone(), self.offset));
            COUNT[GIVEN].fetch_add(1, Relaxed);
        }
    }
}

/// The size class of a slot for `bytes` (the power of two from [`LEAST`]
/// that holds it); `None` past [`LARGEST`].
fn class_of(bytes: u64) -> Option<usize> {
    (bytes <= LARGEST).then(|| (bytes.max(LEAST).next_power_of_two() / LEAST).trailing_zeros() as usize)
}

/// The bytes of a slot of `class`.
fn slot_bytes(class: usize) -> u64 {
    LEAST << class
}

/// Classes from [`LEAST`] to [`LARGEST`].
const CLASSES: usize = (LARGEST / LEAST).trailing_zeros() as usize + 1;

/// The free slots of each class, and the shared buffers made (their bytes
/// are in the ledger as the compare's hash buffers).
struct Pool {
    free: [Vec<(ID3D12Resource, u64)>; CLASSES],
    chunks: u64,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Pool {}

static POOL: Mutex<Pool> = Mutex::new(Pool { free: [const { Vec::new() }; CLASSES], chunks: 0 });

// Since the start.
const TAKEN: usize = 0;
const GIVEN: usize = 1;
const OWN: usize = 2;
static COUNT: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// A hash buffer of `bytes`: a slot of a shared buffer (`make` makes one of
/// [`CHUNK`] bytes when the class has none free), or, past [`LARGEST`] or
/// without the switch, a buffer of its own (`make` with `bytes`).
pub(crate) fn take(bytes: u64, make: impl Fn(u64) -> Option<ID3D12Resource>) -> Option<HashBuf> {
    let class = class_of(bytes).filter(|_| on());
    let Some(class) = class else {
        COUNT[OWN].fetch_add(1, Relaxed);
        return make(bytes).map(HashBuf::own);
    };
    let mut pool = POOL.lock().unwrap_or_else(|e| e.into_inner());
    if pool.free[class].is_empty() {
        let chunk = make(CHUNK)?;
        let size = slot_bytes(class);
        // (Highest first: slots are taken from the end.)
        pool.free[class].extend((0..CHUNK / size).rev().map(|i| (chunk.clone(), i * size)));
        pool.chunks += 1;
    }
    let (buffer, offset) = pool.free[class].pop()?;
    COUNT[TAKEN].fetch_add(1, Relaxed);
    Some(HashBuf { buffer, offset, class: Some(class) })
}

/// For the line of the card's memory by owner (`crate::vram`): the shared
/// buffers and their slots.
pub(crate) fn line() -> String {
    let (chunks, free) = {
        let pool = POOL.lock().unwrap_or_else(|e| e.into_inner());
        (pool.chunks, pool.free.iter().map(Vec::len).sum::<usize>())
    };
    format!(
        "; the compare's hash buffers as slots of shared ones (MUD_HASH_POOL {}): {} shared buffers ({} MB), {} slots free; since the \
         start {} taken, {} given back, {} buffers of their own",
        if on() { "on" } else { "off" },
        chunks,
        (chunks * CHUNK) >> 20,
        free,
        COUNT[TAKEN].load(Relaxed),
        COUNT[GIVEN].load(Relaxed),
        COUNT[OWN].load(Relaxed),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `MUD_HASH_POOL`: on by default since 2026-12-13 (the user's fast
    /// drive with the memory set: no collapse; the user: make what we have
    /// right now default); `0` or `off` turns it off.
    #[test]
    fn on_unless_zero_or_off() {
        assert!(on_of(None) && on_of(Some("1")));
        assert!(!on_of(Some("0")) && !on_of(Some(" off ")));
    }

    #[test]
    fn slots_go_by_powers_of_two_from_256_bytes() {
        assert_eq!(class_of(0), Some(0));
        assert_eq!(class_of(48), Some(0));
        assert_eq!(class_of(256), Some(0));
        assert_eq!(class_of(257), Some(1));
        assert_eq!(class_of(1056), Some(3), "a 4 MiB window's 66 hashes");
        assert_eq!(class_of(LARGEST), Some(CLASSES - 1));
        assert_eq!(class_of(LARGEST + 1), None, "a buffer of its own");
        assert_eq!(slot_bytes(3), 2048);
        assert_eq!(CLASSES, 9);
    }
}
