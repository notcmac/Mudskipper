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
//!
//! Paced since 2026-12-13 ([`let_go_due`], [`next_wait_ms`]): a friend's
//! RTX 5080 benchmark (a 49 GB commit limit, 32 GB of RAM and a small page
//! file; about 1.4 to 3.9 GB left in play) had the valve engaged for the
//! rest of the session, and each sweep's let-go gave back 0 to 16 MB while
//! the title made every host list, draw state and send buffer again on its
//! next frame: one frame of 66 to 103 ms every second (p99 17-29 ms before
//! the valve engaged, 67-99 ms after; 1% low 11.9 fps against vodka's 23.8
//! on the same PC and route). The other dev's word was "memory release and
//! it refills". Now a let-go that gives back little doubles the wait before
//! the next (2 s up to 5 min); one that gives back 64 MB or more keeps the
//! sweep's pace; under a quarter of the floor (1 GiB), or 512 MB less left
//! than at the last let-go, one is made at once.
//!
//! And the room the page files can still grow into counts as left since
//! 2026-12-13 ([`grow_room`]): the friend's page file was Windows' to size
//! (its default; the launcher read the setting as such), so 49 GB was only
//! its size of the moment and Windows grows it as commit nears the limit, up
//! to three times the PC's memory (a tenth of 8 of its disk at most). The
//! valve read 3.6 GB left as danger where tens of GB more could be had; the
//! user's own PC, with a 128 GB page file set, never came near the line. The
//! user: "it needs to be as playable as my version as a brand new person
//! too". A page file of a set largest size counts up to that size; none, or
//! one of one fixed size, adds nothing, as before. The disk's free space
//! (less 2 GiB) caps it.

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

/// The pacing of the let-gos (2026-12-13, the module's doc): the first wait
/// after one that gave back little, doubled after each such one up to
/// [`MOST_WAIT_MS`].
const FIRST_WAIT_MS: u64 = 2_000;
/// The longest wait between let-goes that give back little.
const MOST_WAIT_MS: u64 = 300_000;
/// A let-go that gave back at least this much keeps the sweep's pace (the
/// friend's gave back 0 to 16 MB).
const GAVE_ENOUGH: u64 = 64 << 20;
/// This much less left than at the last let-go makes the next due at once.
const FELL: u64 = 512 << 20;
/// The wait after the last let-go (0: every sweep), when the next is due
/// ([`crate::host::now_ms`]), and the commit left at the last one.
static WAIT_MS: AtomicU64 = AtomicU64::new(0);
static NEXT_MS: AtomicU64 = AtomicU64::new(0);
static LEFT_AT_LAST: AtomicU64 = AtomicU64::new(u64::MAX);
/// Whether this sweep lets go ([`sample`] decides, [`letting_go`] says).
static DUE: AtomicBool = AtomicBool::new(false);

/// Whether a let-go is due with `left` bytes to commit under `floor` at
/// `now_ms`, the next being due at `next_ms` and `left_at_last` having been
/// left at the last one (2026-12-13): at once in real danger (under a
/// quarter of the floor) or once the commit left has fallen [`FELL`] since
/// the last let-go; else when the wait is over. Pure.
fn let_go_due(left: u64, floor: u64, now_ms: u64, next_ms: u64, left_at_last: u64) -> bool {
    left < floor / 4 || left.saturating_add(FELL) < left_at_last || now_ms >= next_ms
}

/// The wait after a let-go that gave back `given` bytes, the last wait
/// having been `wait_ms` (2026-12-13): none while let-gos give back
/// [`GAVE_ENOUGH`], else doubled from [`FIRST_WAIT_MS`] up to
/// [`MOST_WAIT_MS`]. Pure.
fn next_wait_ms(wait_ms: u64, given: u64) -> u64 {
    if given >= GAVE_ENOUGH { 0 } else { wait_ms.saturating_mul(2).clamp(FIRST_WAIT_MS, MOST_WAIT_MS) }
}

/// The commit left, in bytes, from Windows, with the room the page files
/// can still grow into ([`grow_room`], 2026-12-13).
fn commit_left() -> Option<u64> {
    headroom().map(|(commit, _)| commit)
}

/// The commit left as [`commit_left`] counts it, and the free physical
/// memory, in bytes: the streamed memory's cap of pages kept for reuse
/// (`crate::pager`, 2026-12-22) reads both from one call.
pub(crate) fn headroom() -> Option<(u64, u64)> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    // SAFETY: plain data the call fills in.
    let mut m: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    m.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
    // SAFETY: a sized structure.
    if unsafe { GlobalMemoryStatusEx(&mut m) } == 0 {
        return None;
    }
    let room = grow_room(m.ullTotalPhys, m.ullTotalPageFile);
    Some((m.ullAvailPageFile.saturating_add(room), m.ullAvailPhys))
}

const GIB: u64 = 1 << 30;

/// A page file Windows is set to make (`PagingFiles`): its drive (`'?'`:
/// the system's) and its largest size in MiB, `None` where Windows sizes it
/// (2026-12-13).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PageFile {
    drive: char,
    most_mib: Option<u64>,
}

/// The page files of `PagingFiles`' value (entries NUL-separated, each
/// `c:\pagefile.sys [smallest largest]` in MiB; `?:\pagefile.sys`, no
/// sizes, or sizes of 0: Windows sizes it), as the launcher reads them
/// (`launcher::cmac::page_files_most`, `pcchecks::paging`). Pure.
fn page_files(setting: &str) -> Vec<PageFile> {
    setting
        .split('\0')
        .map(str::trim)
        .filter(|e| !e.is_empty())
        .filter_map(|entry| {
            let drive = entry.chars().next()?.to_ascii_uppercase();
            let words: Vec<&str> = entry.split_whitespace().collect();
            let most = words.get(2).and_then(|w| w.parse::<u64>().ok()).filter(|&mb| mb > 0);
            Some(PageFile { drive, most_mib: most })
        })
        .collect()
}

/// The most a page file can grow to, in bytes: its set largest size, or
/// for one Windows sizes three times the PC's memory `ram` (4 GiB at the
/// least), an eighth of its disk `disk` at most (Windows' own rule for a
/// page file it sizes). Pure.
fn page_file_most(file: PageFile, ram: u64, disk: u64) -> u64 {
    match file.most_mib {
        Some(mib) => mib * MIB,
        None => ram.saturating_mul(3).max(4 * GIB).min(disk / 8),
    }
}

/// The room the page files can still grow into, in bytes: what they can
/// grow to (`most`, summed) less their size now (`now`, the commit limit
/// less the PC's memory), at most the free space of their disks less 2 GiB
/// each (`free`, summed). Pure.
fn room_of(most: u64, now: u64, free: u64) -> u64 {
    most.saturating_sub(now).min(free)
}

/// [`room_of`] for this PC with `ram` bytes of memory and a commit limit of
/// `limit` (2026-12-13, the module's doc): the page files read once, their
/// disks' free space at each sample. 0 where the setting cannot be read.
fn grow_room(ram: u64, limit: u64) -> u64 {
    static FILES: OnceLock<Vec<PageFile>> = OnceLock::new();
    let files = FILES.get_or_init(|| {
        let files = paging_files().map(|s| page_files(&s)).unwrap_or_default();
        tracing::info!(?files, "commit valve (CMAC_COMMIT_VALVE): the page files Windows is set to make; the room they can still grow into counts as left");
        files
    });
    if files.is_empty() {
        return 0;
    }
    let system = std::env::var("SystemDrive").ok().and_then(|d| d.chars().next()).map_or('C', |c| c.to_ascii_uppercase());
    let mut most = 0u64;
    let mut free = 0u64;
    let mut drives: Vec<char> = Vec::new();
    for file in files {
        let drive = if file.drive == '?' { system } else { file.drive };
        let Some((disk, disk_free)) = disk_space(drive) else { continue };
        most = most.saturating_add(page_file_most(*file, ram, disk));
        if !drives.contains(&drive) {
            drives.push(drive);
            free = free.saturating_add(disk_free.saturating_sub(2 * GIB));
        }
    }
    room_of(most, limit.saturating_sub(ram), free)
}

/// `PagingFiles`, NUL between the entries; `None` where it cannot be read
/// (the launcher's `paging_files`, 2026-12-13).
fn paging_files() -> Option<String> {
    use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_MULTI_SZ, RegGetValueW};
    let key: Vec<u16> = "SYSTEM\\CurrentControlSet\\Control\\Session Manager\\Memory Management\0".encode_utf16().collect();
    let value: Vec<u16> = "PagingFiles\0".encode_utf16().collect();
    let mut buffer = vec![0u16; 4096];
    let mut size = (buffer.len() * 2) as u32;
    // SAFETY: names NUL-ended; the buffer and its size in bytes are ours.
    let read = unsafe {
        RegGetValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), value.as_ptr(), RRF_RT_REG_MULTI_SZ, std::ptr::null_mut(), buffer.as_mut_ptr().cast(), &mut size)
    };
    if read != 0 {
        return None;
    }
    buffer.truncate(size as usize / 2);
    Some(String::from_utf16_lossy(&buffer))
}

/// The size of drive `drive`'s disk and its free space, in bytes.
fn disk_space(drive: char) -> Option<(u64, u64)> {
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let root: Vec<u16> = format!("{drive}:\\\0").encode_utf16().collect();
    let (mut free_to_us, mut total, mut free) = (0u64, 0u64, 0u64);
    // SAFETY: a NUL-ended root and three numbers of ours.
    (unsafe { GetDiskFreeSpaceExW(root.as_ptr(), &mut free_to_us, &mut total, &mut free) } != 0).then_some((total, free))
}

/// Whether the valve is engaged after a sample of `left` bytes, it having
/// been `was`: under `floor`, and until `floor` + [`AGAIN`].
fn next_pressed(was: bool, left: u64, floor: u64) -> bool {
    if was { left < floor + AGAIN } else { left < floor }
}

/// Samples the commit left (the sweep, once a second).
pub(crate) fn sample() {
    // Streamed memory's kept pages under low memory, with or without the
    // valve (`CMAC_STREAM_KEEP_COMMIT`, 2026-12-22).
    crate::pager::second();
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
            // (Paced afresh at the next engagement, 2026-12-13.)
            WAIT_MS.store(0, Relaxed);
            NEXT_MS.store(0, Relaxed);
            LEFT_AT_LAST.store(u64::MAX, Relaxed);
        }
    }
    // Whether this sweep lets go (2026-12-13, the module's doc).
    let due = now && let_go_due(left, floor(), crate::host::now_ms(), NEXT_MS.load(Relaxed), LEFT_AT_LAST.load(Relaxed));
    DUE.store(due, Relaxed);
}

/// Under the floor: what can be made again goes.
pub(crate) fn pressed() -> bool {
    on() && PRESSED.load(Relaxed)
}

/// Under the floor and a let-go due at this sweep (2026-12-13): the windows
/// of title memory idle for 2 s go only then (`crate::shadow`), as the rest
/// does in [`valve`], so a let-go that gives back little is not made again
/// every second.
pub(crate) fn letting_go() -> bool {
    pressed() && DUE.load(Relaxed)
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
    // Only at a sweep the pacing lets go at (2026-12-13, the module's doc).
    if !letting_go() {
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
    // The wait before the next let-go (2026-12-13): said when it grows.
    let was_wait = WAIT_MS.load(Relaxed);
    let wait = next_wait_ms(was_wait, given);
    WAIT_MS.store(wait, Relaxed);
    NEXT_MS.store(crate::host::now_ms().saturating_add(wait), Relaxed);
    LEFT_AT_LAST.store(HEADROOM.load(Relaxed), Relaxed);
    if wait > was_wait {
        tracing::info!(
            given_mb = given / MIB,
            left_mb = HEADROOM.load(Relaxed) / MIB,
            next_in_s = wait / 1000,
            "commit valve (CMAC_COMMIT_VALVE): the let-go gave back little; the next one waits (it comes at once under a quarter of the floor, or with 512 MB less left)"
        );
    }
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

    /// The friend's benchmark of 2026-12-13: engaged for the session, each
    /// let-go gave back 0 to 16 MB and cost a frame of 66 to 103 ms every
    /// second. A let-go that gives back little waits longer each time, up to
    /// 5 min; one that gives back enough keeps the sweep's pace.
    #[test]
    fn a_let_go_that_gives_back_little_waits_longer_each_time() {
        let mut wait = 0;
        let mut waits = Vec::new();
        for _ in 0..10 {
            wait = next_wait_ms(wait, 16 << 20);
            waits.push(wait / 1000);
        }
        assert_eq!(waits, [2, 4, 8, 16, 32, 64, 128, 256, 300, 300]);
        assert_eq!(next_wait_ms(300_000, 64 << 20), 0, "a let-go that gave back enough keeps the pace");
        assert_eq!(next_wait_ms(0, 0), FIRST_WAIT_MS);
    }

    /// The page files' setting read as the launcher reads it, and the room
    /// they can grow into (2026-12-13): the friend's PC (32 GB, Windows
    /// sizing its page file, a commit limit of 49 GB) had tens of GB to grow
    /// into where the valve saw 3.6 GB left; a page file of one fixed size
    /// (the user's 128 GB) or none adds nothing.
    #[test]
    fn the_room_a_page_file_can_grow_into_counts_as_left() {
        let managed = PageFile { drive: '?', most_mib: None };
        assert_eq!(page_files("?:\\pagefile.sys"), [managed]);
        assert_eq!(page_files("c:\\pagefile.sys 0 0\0"), [PageFile { drive: 'C', most_mib: None }]);
        assert_eq!(page_files("C:\\pagefile.sys"), [PageFile { drive: 'C', most_mib: None }]);
        assert_eq!(
            page_files("C:\\pagefile.sys 4096 8192\0D:\\pagefile.sys 131072 131072\0"),
            [PageFile { drive: 'C', most_mib: Some(8192) }, PageFile { drive: 'D', most_mib: Some(131_072) }]
        );
        assert!(page_files("").is_empty());
        let ram = 31_801 * MIB;
        // Windows sizes it: three times the memory, an eighth of the disk at most.
        assert_eq!(page_file_most(managed, ram, 2048 * GIB), 3 * ram);
        assert_eq!(page_file_most(managed, ram, 400 * GIB), 50 * GIB);
        assert_eq!(page_file_most(managed, GIB, 2048 * GIB), 4 * GIB);
        // The friend's: 17.4 GB now, 93 GB most, 200 GB free: about 76 GB to grow into.
        let now = 49_209 * MIB - ram;
        let room = room_of(page_file_most(managed, ram, 2048 * GIB), now, 200 * GIB);
        assert!(room > 70 * GIB && room < 80 * GIB, "{room}");
        assert!(!next_pressed(false, 3_605 * MIB + room, FLOOR), "the valve stays open");
        // Little free space caps it.
        assert_eq!(room_of(3 * ram, now, 5 * GIB), 5 * GIB);
        // A page file of one fixed size, at its size: nothing more.
        let fixed = PageFile { drive: 'C', most_mib: Some(131_072) };
        assert_eq!(room_of(page_file_most(fixed, ram, 2048 * GIB), 128 * GIB, 500 * GIB), 0);
    }

    /// Due when the wait is over, at once in real danger or when the commit
    /// left fell 512 MB since the last let-go.
    #[test]
    fn a_let_go_is_due_after_the_wait_in_danger_or_after_a_fall() {
        let floor = 4 * GIB;
        let left = 3 * GIB + 600 * MIB;
        // The friend's case: 3.6 GB left, 3.6 GB left at the last one, 30 s to wait.
        assert!(!let_go_due(left, floor, 10_000, 40_000, left));
        assert!(let_go_due(left, floor, 40_000, 40_000, left), "the wait is over");
        assert!(let_go_due(GIB - 1, floor, 10_000, 40_000, left), "under a quarter of the floor");
        assert!(let_go_due(left - 513 * MIB, floor, 10_000, 40_000, left), "512 MB less left than at the last");
        assert!(!let_go_due(left - 500 * MIB, floor, 10_000, 40_000, left));
        // The first of an engagement: nothing waits.
        assert!(let_go_due(left, floor, 10_000, 0, u64::MAX));
    }
}
