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

/// The card's memory by the title's call site of the reservation it copies
/// (`MUD_VRAM_BY_SITE`, a diagnostic).
pub mod sites;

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

/// `MUD_TITLE_COMMIT_ON_TOUCH` (`mudskipper_hle`'s xmem `touch`): the
/// functions that commit a reserved page of the title's GPU-reached memory
/// at its first touch, and a range before the kernel or the card uses it.
static TOUCH: std::sync::OnceLock<(fn(usize, bool) -> bool, fn(usize, usize))> = std::sync::OnceLock::new();

/// Since the start, for the line of RAM by owner (`crate::ram`): pages
/// committed at first touch and their bytes; ranges committed before the
/// kernel or the card used them and the bytes so committed anew;
/// reservations made without their commit and their bytes; faults whose
/// page another had committed by their handler (made again all the same).
pub static TOUCH_COUNTS: [std::sync::atomic::AtomicU64; 7] = [const { std::sync::atomic::AtomicU64::new(0) }; 7];

/// The title's memory is committed at first touch (`MUD_TITLE_COMMIT_ON_TOUCH`):
/// `commit` commits the page an access (a write: its `bool`) faulted on if
/// it is such memory (whether the access can be made again), `precommit` a
/// range before the kernel or the card uses it.
pub fn set_commit_on_touch(commit: fn(usize, bool) -> bool, precommit: fn(usize, usize)) {
    let _ = TOUCH.set((commit, precommit));
}

/// A fault at `at` (`write`: of a write): the page committed if it is title
/// memory committed at touch; whether the access can be made again.
pub(crate) fn commit_on_touch(at: usize, write: bool) -> bool {
    TOUCH.get().is_some_and(|t| (t.0)(at, write))
}

/// `[at, at + len)` is about to be opened for the card in place: what of it
/// is committed at touch is committed now.
pub(crate) fn precommit(at: usize, len: usize) {
    if let Some(t) = TOUCH.get() {
        (t.1)(at, len);
    }
}

/// Every reservation told (base, bytes, the protection the title asked for),
/// for the line of RAM by owner (`crate::ram`).
pub(crate) fn all() -> Vec<(usize, usize, u32)> {
    REGIONS.read().unwrap_or_else(|e| e.into_inner()).clone()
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

/// Of `regions`: the smallest holding `at`, else the nearest below it and
/// the nearest above it.
fn around(regions: &[Region], at: usize) -> (Option<Region>, Option<Region>, Option<Region>) {
    let holder = regions.iter().filter(|r| r.0 <= at && at - r.0 < r.1).min_by_key(|r| r.1).copied();
    if holder.is_some() {
        return (holder, None, None);
    }
    let below = regions.iter().filter(|r| r.0 <= at).max_by_key(|r| r.0 + r.1).copied();
    let above = regions.iter().filter(|r| r.0 > at).min_by_key(|r| r.0).copied();
    (None, below, above)
}

/// For a lost device's faulting address taken as the title's
/// (`crate::host::loss`): the reservation holding `at`, or the nearest
/// ones around it.
pub(crate) fn at_loss(at: usize) -> String {
    let regions = REGIONS.read().unwrap_or_else(|e| e.into_inner());
    match around(&regions, at) {
        (Some((base, len, protect)), ..) => {
            format!(" in the title's reservation {base:#x}+{len:#x} (protection {protect:#x}, offset {:#x});", at - base)
        }
        (None, below, above) => {
            let mut text = format!(" in none of the title's {} reservations", regions.len());
            if let Some((base, len, _)) = below {
                text.push_str(&format!(", the nearest below {base:#x}+{len:#x} ({:#x} past its end)", at - (base + len)));
            }
            if let Some((base, len, _)) = above {
                text.push_str(&format!(", the nearest above {base:#x}+{len:#x} ({:#x} before it)", base - at));
            }
            text.push(';');
            text
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_is_placed_among_the_reservations() {
        let regions = [(0x1000, 0x1000, 1), (0x1000, 0x10_0000, 2), (0x20_0000, 0x1000, 3)];
        assert_eq!(around(&regions, 0x1800), (Some((0x1000, 0x1000, 1)), None, None));
        assert_eq!(around(&regions, 0x8000), (Some((0x1000, 0x10_0000, 2)), None, None));
        assert_eq!(around(&regions, 0x18_0000), (None, Some((0x1000, 0x10_0000, 2)), Some((0x20_0000, 0x1000, 3))));
        assert_eq!(around(&regions, 0x30_0000), (None, Some((0x20_0000, 0x1000, 3)), None));
        assert_eq!(around(&[], 5), (None, None, None));
    }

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
