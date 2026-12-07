//! The title's reservations by their console labels, for what is decided by
//! the kind of memory a range lies in: readback objects in the coherent
//! heaps (`crate::readbacks`, `MUD_READBACK_EVENTS`) and constant fills
//! from the transient pool (`crate::host` `fillclose`, `MUD_FILL_CLOSE`).
//! Ported from larp (cnf-amd 2026.12.05-amd-4.2, `larp-gpu/src/regions.rs`
//! `coherent` and `in_execute_read`, GPL-3.0-or-later). Told by
//! `mudskipper_hle`'s `XMemVirtualAlloc` with the protection the title
//! asked for; nothing else reads it.

use std::sync::RwLock;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

/// The console's "GPU coherent" label in a reservation's protection: the
/// title's coherent heaps (protection 0x22004), from which buffers with
/// cpu_kind 2 or 3 are allocated.
const GPU_COHERENT: u32 = 0x2_0000;

/// The console's "GPU execute-read" label: on the graphics heap only the
/// transient pool carries it (larp's census, protection 0x8404). The GPU
/// never writes such memory.
const GPU_EXECUTE_READ: u32 = 0x8000;

/// A reservation: base, bytes, the protection the title asked for.
type Region = (usize, usize, u32);

/// Every reservation told, the parts of one the title split kept beside it
/// (an address belongs to the smallest that holds it).
static REGIONS: RwLock<Vec<Region>> = RwLock::new(Vec::new());
/// Of them, those labelled GPU coherent, and those labelled GPU
/// execute-read (a first look that leaves most ranges out at once).
static COHERENT: RwLock<Vec<(usize, usize)>> = RwLock::new(Vec::new());
static EXECUTE_READ: RwLock<Vec<(usize, usize)>> = RwLock::new(Vec::new());
static ANY_COHERENT: AtomicBool = AtomicBool::new(false);
static ANY_EXECUTE_READ: AtomicBool = AtomicBool::new(false);

/// The title reserved (or committed a part of) `[at, at + len)` asking for
/// the console protection `protect`. Nothing for a null address.
pub fn title_reserved(at: usize, len: usize, protect: u32) {
    if at == 0 || len == 0 {
        return;
    }
    {
        let mut regions = REGIONS.write().unwrap_or_else(|e| e.into_inner());
        match regions.iter_mut().find(|r| r.0 == at && r.1 == len) {
            Some(r) => r.2 = protect,
            None => regions.push((at, len, protect)),
        }
    }
    let note = |list: &RwLock<Vec<(usize, usize)>>, any: &AtomicBool| {
        let mut list = list.write().unwrap_or_else(|e| e.into_inner());
        if !list.contains(&(at, len)) {
            list.push((at, len));
        }
        any.store(true, Relaxed);
    };
    if protect & GPU_COHERENT != 0 {
        note(&COHERENT, &ANY_COHERENT);
    }
    if protect & GPU_EXECUTE_READ != 0 {
        note(&EXECUTE_READ, &ANY_EXECUTE_READ);
    }
}

/// Whether all of `[at, at + len)` lies in one reservation labelled GPU
/// coherent; a `len` of 0 asks about the byte at `at`.
pub(crate) fn in_coherent(at: usize, len: usize) -> bool {
    if !ANY_COHERENT.load(Relaxed) {
        return false;
    }
    let end = at.saturating_add(len.max(1));
    COHERENT.read().unwrap_or_else(|e| e.into_inner()).iter().any(|&(base, n)| base <= at && end <= base + n)
}

/// Whether all of `[at, at + len)` lies in one reservation labelled GPU
/// execute-read that is the smallest holding each of its bytes (no smaller
/// reservation inside it meets the range).
pub(crate) fn in_execute_read(at: usize, len: usize) -> bool {
    if !ANY_EXECUTE_READ.load(Relaxed) {
        return false;
    }
    let end = at.saturating_add(len.max(1));
    if !EXECUTE_READ.read().unwrap_or_else(|e| e.into_inner()).iter().any(|&(base, n)| base <= at && end <= base + n) {
        return false;
    }
    let regions = REGIONS.read().unwrap_or_else(|e| e.into_inner());
    let Some(holder) = regions.iter().filter(|r| r.0 <= at && at - r.0 < r.1).min_by_key(|r| r.1) else {
        return false;
    };
    holder.2 & GPU_EXECUTE_READ != 0
        && end <= holder.0 + holder.1
        && !regions.iter().any(|r| r.0 > at && r.0 < end && r.1 < holder.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// (Addresses of their own: the registry is the process's.)
    #[test]
    fn ranges_are_told_by_their_smallest_reservation() {
        const POOL: usize = 0x7e00_0000_0000;
        title_reserved(POOL, 0x10_0000, 0x8404);
        assert!(in_execute_read(POOL + 0x100, 0x40));
        // Past its end, or not wholly inside.
        assert!(!in_execute_read(POOL + 0xF_FFF0, 0x40));
        // A part the title gave a protection of its own, without the label.
        title_reserved(POOL + 0x8_0000, 0x1_0000, 0x404);
        assert!(!in_execute_read(POOL + 0x8_0100, 0x40));
        assert!(!in_execute_read(POOL + 0x7_FFF0, 0x40));
        assert!(in_execute_read(POOL + 0x100, 0x40));
        // The coherent label.
        const HEAP: usize = 0x7e10_0000_0000;
        assert!(!in_coherent(HEAP, 0x100));
        title_reserved(HEAP, 0x20_0000, 0x22004);
        assert!(in_coherent(HEAP + 0x1000, 0x100));
        assert!(!in_coherent(HEAP + 0x1F_FF00, 0x200));
        assert!(!in_execute_read(HEAP, 0x100));
        // A null address is nothing.
        title_reserved(0, 0x1000, 0x8404);
        assert!(!in_execute_read(0, 0x10));
    }
}
