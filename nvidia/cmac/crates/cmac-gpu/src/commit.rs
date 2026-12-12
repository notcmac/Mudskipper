//! The PC's commit headroom, and cmac's caches let go when it runs out
//! (`CMAC_COMMIT_VALVE=1`, read once; off by default). Ported from
//! Mudskipper (`mudskipper-gpu` `commit.rs`, GPL-3.0-or-later), engine
//! exchange §4.11, around cmac's own caches.
//!
//! Everything the layer holds counts against the PC's commit limit (its
//! memory plus the page file), buffers in the card's own memory too. When
//! nothing is left to commit every allocation fails, the title's too (cmac
//! commits about 41 GB in play on a 32 GB PC; `cmac-hle` `xmem` only says
//! so when the limit is reached). Free physical memory says nothing of it.
//!
//! The sweep samples the headroom once a second ([`sample`]). Under the
//! floor (4 GiB; `CMAC_COMMIT_FLOOR_MB`; left again 2 GiB above it) the
//! valve ([`valve`]) lets go, each sweep, of what can be made again: windows
//! of title memory idle for 2 s (`crate::shadow::let_go_idle`, [`pressed`]),
//! the host lists and draw states kept idle (`crate::list`), the spare
//! snapshot memory of the sends (`crate::cardsend`), and the process heap's
//! free pages. It says so once, then counts. Over the floor nothing
//! changes.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

const MIB: u64 = 1 << 20;

/// Whether the headroom is looked at (`CMAC_COMMIT_VALVE=1`, as the
/// module's doc says; Mudskipper(1) had it on unless `0`, off unless set
/// since the 2026-12-06 evening merge, plan rule 1).
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    // On by default again, as in the previous build (Mudskipper(1)), at the user's word: keep the previous build's switch settings on both engines (2026-12-07).
    *ON.get_or_init(|| std::env::var_os("CMAC_COMMIT_VALVE").is_none_or(|v| v != "0"))
}

/// Under this much commit left the valve lets go (`CMAC_COMMIT_FLOOR_MB`,
/// 4096).
const FLOOR: u64 = 4 << 30;

fn floor() -> u64 {
    static BYTES: OnceLock<u64> = OnceLock::new();
    *BYTES.get_or_init(|| {
        std::env::var("CMAC_COMMIT_FLOOR_MB").ok().and_then(|v| v.trim().parse::<u64>().ok()).map_or(FLOOR, |mb| mb * MIB)
    })
}

/// The valve lets go again only this far above the floor.
const AGAIN: u64 = 2 << 30;

/// The last sample: commit left in bytes (`u64::MAX`: none yet).
static HEADROOM: AtomicU64 = AtomicU64::new(u64::MAX);
static PRESSED: AtomicBool = AtomicBool::new(false);

/// The commit left, in bytes, from Windows.
fn commit_left() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    // SAFETY: plain data the call fills in.
    let mut m: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    m.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
    // SAFETY: a sized structure.
    (unsafe { GlobalMemoryStatusEx(&mut m) } != 0).then_some(m.ullAvailPageFile)
}

/// Whether the valve is engaged after a sample of `left` bytes, it having
/// been `was`: under `floor`, and until `floor` + [`AGAIN`].
fn next_pressed(was: bool, left: u64, floor: u64) -> bool {
    if was { left < floor + AGAIN } else { left < floor }
}

/// Samples the commit left (the sweep, once a second).
pub(crate) fn sample() {
    if !on() {
        return;
    }
    let Some(left) = commit_left() else {
        return;
    };
    HEADROOM.store(left, Relaxed);
    let was = PRESSED.load(Relaxed);
    let now = next_pressed(was, left, floor());
    if now != was {
        PRESSED.store(now, Relaxed);
        if !now {
            tracing::info!("commit valve released: {} MB left to commit (CMAC_COMMIT_VALVE)", left / MIB);
        }
    }
}

/// Under the floor: what can be made again goes.
pub(crate) fn pressed() -> bool {
    on() && PRESSED.load(Relaxed)
}

/// Engagements since the start, sweeps it let go at, and the private bytes
/// the process had less right after them.
static ENGAGED: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
static WAS_ENGAGED: AtomicBool = AtomicBool::new(false);
static COMPACTED_AT: AtomicU64 = AtomicU64::new(0);

/// The process's private bytes.
fn private_bytes() -> u64 {
    use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut c = PROCESS_MEMORY_COUNTERS { cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32, ..Default::default() };
    // SAFETY: our own process and a sized structure.
    unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) };
    c.PagefileUsage as u64
}

/// Gives the process heap's free pages back, at most every ten seconds.
fn compact_heap() {
    let now = crate::host::now_ms();
    let last = COMPACTED_AT.load(Relaxed);
    if last != 0 && now < last + 10_000 {
        return;
    }
    COMPACTED_AT.store(now.max(1), Relaxed);
    use windows_sys::Win32::System::Memory::{GetProcessHeap, HeapCompact};
    // SAFETY: the process heap, which lives as long as the process; the
    // call only walks it under its own lock.
    unsafe { HeapCompact(GetProcessHeap(), 0) };
}

/// Each sweep while [`pressed`]: lets go of cmac's caches that can be made
/// again, then the heap's free pages. Said once when the valve first
/// engages.
pub(crate) fn valve() {
    if !pressed() {
        WAS_ENGAGED.store(false, Relaxed);
        return;
    }
    let before = private_bytes();
    crate::list::let_go_idle_lists();
    crate::cardsend::let_go_spare();
    compact_heap();
    let after = private_bytes();
    let given = before.saturating_sub(after);
    ENGAGED[1].fetch_add(1, Relaxed);
    ENGAGED[2].fetch_add(given, Relaxed);
    if !WAS_ENGAGED.swap(true, Relaxed) {
        let n = ENGAGED[0].fetch_add(1, Relaxed) + 1;
        let left = HEADROOM.load(Relaxed) / MIB;
        tracing::warn!(
            times = n,
            left_mb = left,
            floor_mb = floor() / MIB,
            given_mb = given / MIB,
            private_mb = after / MIB,
            "commit valve (CMAC_COMMIT_VALVE): little left to commit, letting go of idle windows after 2 s, idle \
             host lists, spare send memory and the heap's free pages until {} MB are left",
            (floor() + AGAIN) / MIB
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIB: u64 = 1 << 30;

    #[test]
    fn the_valve_engages_under_the_floor_and_lets_go_above_it_with_room() {
        let floor = 4 * GIB;
        assert!(!next_pressed(false, 5 * GIB, floor));
        assert!(!next_pressed(false, floor, floor));
        assert!(next_pressed(false, floor - 1, floor));
        assert!(next_pressed(true, 5 * GIB, floor));
        assert!(!next_pressed(true, 6 * GIB, floor));
    }
}
