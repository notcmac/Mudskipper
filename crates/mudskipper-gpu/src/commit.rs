//! The PC's commit headroom, and what the layer's caches do about it
//! (`MUD_COMMIT_VALVE`, on; `0`: caches go by free memory and the card's
//! budget alone, as before).
//!
//! Everything the layer holds counts against the PC's commit limit (its
//! memory plus the page file), the card's own memory too: on the RX 9070
//! XT's driver 1 GiB of buffers in the card's own memory raised the
//! process's private bytes by 1,026 MB and the PC's commit charge by 1,033
//! MB (`tests/allocator_memory.rs`, `commit_by_heap_kind`). When nothing is
//! left to commit every allocation fails, the title's too:
//! play-20261128-120507 had 216 MB left (ours 29,147 MB private, the rest
//! taken by other programs), and the title's file reads then failed with
//! ERROR_NO_SYSTEM_RESOURCES 995 times. Free physical memory says nothing of
//! it: that run had 43 GB free afterwards.
//!
//! The sweep samples the headroom once a second ([`sample`]):
//! - under [`LOW`] (8 GiB; `MUD_COMMIT_LOW_MB`) the host textures keep
//!   what is idle for 30 s at most instead of ten minutes; two empty blocks
//!   of textures stay instead of up to 64 (2 GB of blocks of 32 MiB), one of
//!   staging buffers instead of 8 (512 MB), spare scratch chunks up to 128
//!   MB instead of 1 GiB, 16 spare batch buffers instead of 64;
//! - under the floor (4 GiB; `MUD_COMMIT_FLOOR_MB`; left again 2 GiB
//!   above it) the valve ([`pressed`], [`valve`]) lets go of every cache
//!   that can be made again: idle windows of title memory and staging
//!   buffers after 2 s, idle host textures after 3 s, every empty block,
//!   spare scratch chunks and batch buffers, finished preludes, the
//!   translating threads' caches of views, and the heap's free pages. It
//!   says so once ([`valve`]), then counts in the memory line.
//!
//! Over the low line nothing changes: kept caches save making and filling
//! things again (a texture remade is an upload; a window, a copy of up to 4
//! MiB), and the valve only acts when the alternative is a failed
//! allocation.
//!
//! Beside them, the process's own RAM aim (`MUD_RAM_AIM_MB`, 19000 by
//! default since 2026-12-13, 17000 before that evening, `0` off): over so
//! much of its private commit less the card's own memory, the caches in the
//! PC's memory keep less ([`aim`]).

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

const MIB: u64 = 1 << 20;

/// Whether the headroom is looked at (`MUD_COMMIT_VALVE`; `0`: not).
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_COMMIT_VALVE").is_none_or(|v| v != "0"))
}

/// A size in MiB from `name`, or `default` bytes.
fn mib_setting(name: &str, default: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .map_or(default, |mb| mb * MIB)
}

/// Under this much commit left the caches of the card's memory keep less
/// (`MUD_COMMIT_LOW_MB`, 8192).
pub(crate) const LOW: u64 = 8 << 30;

fn low_line() -> u64 {
    static BYTES: OnceLock<u64> = OnceLock::new();
    *BYTES.get_or_init(|| mib_setting("MUD_COMMIT_LOW_MB", LOW))
}

/// Under this much commit left the valve lets go of everything that can be
/// made again (`MUD_COMMIT_FLOOR_MB`, 4096).
pub(crate) const FLOOR: u64 = 4 << 30;

fn floor() -> u64 {
    static BYTES: OnceLock<u64> = OnceLock::new();
    *BYTES.get_or_init(|| mib_setting("MUD_COMMIT_FLOOR_MB", FLOOR))
}

/// The valve lets go again only this far above the floor: a value near the
/// floor does not engage it every second.
const AGAIN: u64 = 2 << 30;

/// The last sample: commit left in bytes (`u64::MAX`: none yet).
static HEADROOM: AtomicU64 = AtomicU64::new(u64::MAX);
static PRESSED: AtomicBool = AtomicBool::new(false);
static LOW_NOW: AtomicBool = AtomicBool::new(false);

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
    if was {
        left < floor + AGAIN
    } else {
        left < floor
    }
}

/// Samples the commit left (the sweep, once a second). A failed query keeps
/// the last state.
pub(crate) fn sample() {
    if !on() {
        return;
    }
    let Some(left) = commit_left() else {
        return;
    };
    HEADROOM.store(left, Relaxed);
    LOW_NOW.store(left < low_line(), Relaxed);
    let was = PRESSED.load(Relaxed);
    let now = next_pressed(was, left, floor());
    if now != was {
        PRESSED.store(now, Relaxed);
        if !now {
            tracing::info!("commit valve released: {} MB left to commit", left / MIB);
        }
    }
}

/// The commit left at the last sample, in bytes.
pub(crate) fn headroom() -> Option<u64> {
    let left = HEADROOM.load(Relaxed);
    (left != u64::MAX).then_some(left)
}

/// Under [`LOW`]: the caches of the card's memory keep less.
pub(crate) fn low() -> bool {
    on() && LOW_NOW.load(Relaxed)
}

/// Under the floor: everything that can be made again goes ([`valve`]).
pub(crate) fn pressed() -> bool {
    on() && PRESSED.load(Relaxed)
}

/// The longest a cache of the card's memory keeps something idle, in
/// milliseconds, given what it would keep it for (`kept`): 30 s under
/// [`LOW`], 3 s under the floor.
pub(crate) fn card_idle_ms(kept: u64) -> u64 {
    if pressed() {
        kept.min(3_000)
    } else if low() {
        kept.min(30_000)
    } else {
        kept
    }
}

/// Engagements of the valve since the start, sweeps it let go at, and the
/// private bytes the process had less right after them (a sum; what goes on
/// the sweep's thread afterwards is not in it).
static ENGAGED: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
/// The heap was last compacted then ([`crate::host::now_ms`]).
static COMPACTED_AT: AtomicU64 = AtomicU64::new(0);
/// The valve was engaged at the last sweep.
static WAS_ENGAGED: AtomicBool = AtomicBool::new(false);

/// The process's private bytes.
fn private_bytes() -> u64 {
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut c = PROCESS_MEMORY_COUNTERS {
        cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        ..Default::default()
    };
    // SAFETY: our own process and a sized structure.
    unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) };
    c.PagefileUsage as u64
}

/// Gives the process heap's free pages back (`HeapCompact`), at most every
/// ten seconds: our own allocations are a few gigabytes of small blocks,
/// and what was freed of them stays committed in the heap's segments.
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
    // Our small blocks are mimalloc's since 2026-12-13 (`crate::bigalloc`,
    // `MUD_MIMALLOC`): its freed pages given back now, not after its delay.
    crate::bigalloc::mimalloc_collect();
}

/// Each sweep while [`pressed`]: `release` lets go of the caches the
/// caller owns; then the heap's free pages. Said once when the valve first
/// engages, with what it gave back.
pub(crate) fn valve(release: impl FnOnce()) {
    if !pressed() {
        WAS_ENGAGED.store(false, Relaxed);
        return;
    }
    let before = private_bytes();
    release();
    compact_heap();
    let after = private_bytes();
    let given = before.saturating_sub(after);
    ENGAGED[1].fetch_add(1, Relaxed);
    ENGAGED[2].fetch_add(given, Relaxed);
    if !WAS_ENGAGED.swap(true, Relaxed) {
        let n = ENGAGED[0].fetch_add(1, Relaxed) + 1;
        let left = headroom().unwrap_or(0) / MIB;
        if n == 1 {
            tracing::warn!(
                "commit valve (MUD_COMMIT_VALVE=0: off): {left} MB left to commit, under the floor of {} MB \
                 (MUD_COMMIT_FLOOR_MB): letting go of every cache that can be made again (idle windows and \
                 staging after 2 s, idle host textures after 3 s, empty blocks, spare scratch and batch buffers, \
                 finished preludes, the threads' view caches, the heap's free pages) while under {} MB; this \
                 sweep gave back {} MB private at once (more goes on the sweep's thread); {} MB private now",
                floor() / MIB,
                (floor() + AGAIN) / MIB,
                given / MIB,
                after / MIB,
            );
        } else {
            tracing::info!(
                "commit valve engaged again ({n} times): {left} MB left to commit, {} MB private",
                after / MIB
            );
        }
    }
}

/// For the memory line: the commit left, the lines, and what the valve did.
#[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
pub(crate) fn line() -> String {
    if !on() {
        return "commit valve off (MUD_COMMIT_VALVE=0)".into();
    }
    format!(
        "commit left {} MB (caches of the card's memory keep less under {} MB, the valve lets go of every \
         cache under {} MB); valve engaged {} times, at {} sweeps, {} MB given back at once",
        headroom().map_or(0, |b| b / MIB),
        low_line() / MIB,
        floor() / MIB,
        ENGAGED[0].load(Relaxed),
        ENGAGED[1].load(Relaxed),
        ENGAGED[2].load(Relaxed) / MIB,
    )
}

// ---------------------------------------------------------------------------
// The RAM aim (`MUD_RAM_AIM_MB`, step B4 of the memory plan, 2026-12-13).
// ---------------------------------------------------------------------------

/// `MUD_RAM_AIM_MB=<mb>` (unset: [`AIM_DEFAULT_MB`], 19000; `0` or not a
/// number: off): an aim for the process's RAM, measured as its private commit
/// less the card's own memory in use (on this driver the card's memory
/// counts against the process's commit, never in its working set) and less
/// F2's pictures kept in memory (a tool's, `MUD_REC_PICTURES_GB`): the
/// census's measure (`crate::ram`).
///
/// Every RAM policy before it went by the PC's free memory (12 GB free: the
/// caches keep five minutes), which never engages on a PC of 64 GB: in the
/// fast drive of 2026-12-13 (play-1797176300) the measure stood at 14-16 GB
/// and peaked at 18.7 GB with tens of GB free. Over the aim, by how far
/// ([`aim_level`]):
/// - the PC memory caches' idle limit ([`crate::host::ram_idle_ms`]: the
///   windows of title memory, the staging textures keep for their next
///   refresh, the pipeline library's pages) is 10 s, 5 s past 1 GB over, 2 s
///   past 2 GB, instead of five minutes;
/// - the windows are kept to a budget (`MUD_WINDOW_BUDGET_MB`, else 1 GB;
///   ¾ of it past 1 GB over, ½ past 2 GB), those in the PC's memory under
///   1.5 GB (1 GB past 2 GB over) instead of `MUD_WINDOWS_PC_MB`, at most
///   [`AIM_WINDOWS_A_SWEEP`] a sweep;
/// - the staging blocks' cap (`MUD_STAGE_CAP_FRAMES`) is hard: over it no
///   empty block is kept, not even the ready ones, none is made ahead, and
///   the staging kept for refreshes goes after 2 s unused;
/// - spare scratch chunks are kept up to 128 MB, not up to 1 GB;
/// - the big blocks kept for reuse (`MUD_BIG_KEEP`) are given back and none
///   is kept, and mimalloc's free pages are given back (`mi_collect`), at
///   most every [`AIM_RELEASE_EVERY_MS`].
///
/// Nothing runs on the frame's threads but atomic loads: the measure and the
/// releases are the sweep's, on its own thread (`MUD_SWEEP_LATER`), once a
/// second. Left again [`AIM_AGAIN`] under the aim. A line says when it is
/// entered and left, and every five seconds while over: the measure, the
/// aim, and the MB given back by kind.
fn aim_bytes() -> Option<u64> {
    static BYTES: OnceLock<Option<u64>> = OnceLock::new();
    *BYTES.get_or_init(|| {
        let bytes = aim_of(std::env::var("MUD_RAM_AIM_MB").ok().as_deref());
        if let Some(bytes) = bytes {
            tracing::info!(
                mb = bytes / MIB,
                "RAM aim (MUD_RAM_AIM_MB): over this much of the private commit less the card's own memory, the PC memory \
                 caches keep less"
            );
        }
        bytes
    })
}

/// [`aim_bytes`] for the variable's text: unset (or empty)
/// [`AIM_DEFAULT_MB`]; not a number (`off`) or `0`, off. Off unless set
/// before; on by default since 2026-12-13 (the user's fast drive with the
/// memory set: no collapse; the user: make what we have right now default).
fn aim_of(value: Option<&str>) -> Option<u64> {
    let mb = match value.map(str::trim).filter(|v| !v.is_empty()) {
        None => AIM_DEFAULT_MB,
        Some(v) => v.parse::<u64>().ok()?,
    };
    (mb > 0).then(|| mb.saturating_mul(MIB))
}

/// [`aim_of`] unset: 19,000 MB. 19000 by default since 2026-12-13 (17000
/// put the staging in hold mode and starved the inflate cache in the 20:02
/// drive; RAM 16.7 GB at 19000; the user's target is ≤20 GB). 17,000 MB
/// before (the memory plan's B4).
const AIM_DEFAULT_MB: u64 = 19_000;

/// The aim is left only this far under it, so that a measure near it does
/// not turn it on and off every second.
const AIM_AGAIN: u64 = 512 * MIB;

/// The heavy releases over the aim (the kept big blocks, mimalloc's collect)
/// at most this often (ms).
const AIM_RELEASE_EVERY_MS: u64 = 5_000;

/// The line while over the aim at most this often (ms).
const AIM_SAY_EVERY_MS: u64 = 5_000;

/// Over the aim, windows let go a sweep at most (bytes): a window let go is
/// made again on the thread that next asks for it (a buffer made, a copy of
/// up to 4 MiB), so not all at once.
pub(crate) const AIM_WINDOWS_A_SWEEP: u64 = 256 * MIB;

/// The level after a measure of `measure` bytes against `aim`, it having
/// been `was`: 0 under the aim (left only [`AIM_AGAIN`] under it), 1 over it,
/// 2 more than 1 GiB over, 3 more than 2 GiB over.
fn aim_level(was: u8, measure: u64, aim: u64) -> u8 {
    const GIB: u64 = 1 << 30;
    if measure <= aim {
        return u8::from(was > 0 && measure.saturating_add(AIM_AGAIN) > aim);
    }
    match measure - aim {
        over if over > 2 * GIB => 3,
        over if over > GIB => 2,
        _ => 1,
    }
}

/// The PC memory caches' idle limit at `level` (ms; `None`: no limit).
fn aim_idle_for(level: u8) -> Option<u64> {
    match level {
        0 => None,
        1 => Some(10_000),
        2 => Some(5_000),
        _ => Some(2_000),
    }
}

/// The windows' budget at `level` (bytes) of `budget` (`u64::MAX`: none).
fn aim_windows_for(level: u8, budget: u64) -> u64 {
    match level {
        0 => u64::MAX,
        1 => budget,
        2 => budget / 4 * 3,
        _ => budget / 2,
    }
}

/// The cap of windows in the PC's memory at `level` (bytes; `u64::MAX`:
/// none).
fn aim_pc_windows_for(level: u8) -> u64 {
    match level {
        0 => u64::MAX,
        1 | 2 => 1536 * MIB,
        _ => 1024 * MIB,
    }
}

/// The level now ([`aim_level`]; 0 with the aim off).
static AIM_LEVEL: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// The last measure (bytes).
static AIM_MEASURE: AtomicU64 = AtomicU64::new(0);

/// The level now ([`aim_level`]; 0 with the aim off). An atomic load.
pub(crate) fn aim_level_now() -> u8 {
    AIM_LEVEL.load(Relaxed)
}

/// Whether the process is over its RAM aim ([`aim_bytes`]). An atomic load.
pub(crate) fn over_aim() -> bool {
    AIM_LEVEL.load(Relaxed) > 0
}

/// The PC memory caches' idle limit over the aim (ms; `None`: under it).
pub(crate) fn aim_idle_ms() -> Option<u64> {
    aim_idle_for(AIM_LEVEL.load(Relaxed))
}

/// The windows' budget over the aim, given the one asked for
/// (`MUD_WINDOW_BUDGET_MB`; `None`: 1 GiB); `None` under it.
pub(crate) fn aim_windows(budget: Option<u64>) -> Option<u64> {
    let level = AIM_LEVEL.load(Relaxed);
    (level > 0).then(|| aim_windows_for(level, budget.unwrap_or(1 << 30)))
}

/// The cap of windows in the PC's memory over the aim (`u64::MAX`: under
/// it).
pub(crate) fn aim_pc_windows() -> u64 {
    aim_pc_windows_for(AIM_LEVEL.load(Relaxed))
}

/// What the aim saw and gave back since it was last entered.
#[derive(Default)]
struct AimBook {
    /// Entered then ([`crate::host::now_ms`]); the line last said; the heavy
    /// releases last ran.
    since: u64,
    said: u64,
    released: u64,
    /// The windows' and the refresh staging's bytes let go since the start
    /// when it was entered.
    windows_from: u64,
    staging_from: u64,
    /// Bytes given back: kept big blocks, mimalloc's free pages; and the
    /// microseconds mimalloc's collects took.
    big: u64,
    mimalloc: u64,
    collect_us: u64,
    /// The highest measure.
    most: u64,
}

static AIM_BOOK: std::sync::Mutex<Option<AimBook>> = std::sync::Mutex::new(None);

/// Once a second, on the sweep's thread, with the card's memory as
/// `Host::video_memory` gives it: the measure, the level, and over the aim
/// the heavy releases and the lines. Nothing with the aim off.
pub(crate) fn aim(memory: Option<[u64; 4]>) {
    let Some(aim) = aim_bytes() else {
        return;
    };
    // (Without the card's numbers the measure would count its memory too.)
    let Some([_, own, ..]) = memory else {
        return;
    };
    let pictures = crate::overlay::pictures::kept_bytes();
    let measure = private_bytes().saturating_sub(own).saturating_sub(pictures);
    AIM_MEASURE.store(measure, Relaxed);
    let was = AIM_LEVEL.load(Relaxed);
    let level = aim_level(was, measure, aim);
    AIM_LEVEL.store(level, Relaxed);
    crate::bigalloc::hold_back(level > 0);
    if was == 0 && level == 0 {
        return;
    }
    let now = crate::host::now_ms();
    let mb = |b: u64| b / MIB;
    let mut book = AIM_BOOK.lock().unwrap_or_else(|e| e.into_inner());
    if was == 0 {
        *book = Some(AimBook {
            since: now,
            said: now,
            windows_from: crate::shadow::windows_let_go_bytes(),
            staging_from: crate::texture::let_go()[1],
            ..AimBook::default()
        });
        tracing::info!(
            "RAM aim (MUD_RAM_AIM_MB) entered: {} MB (the private commit less the card's own memory {} MB, less F2's \
             pictures {} MB) over the aim of {} MB by {} MB, level {level}: the PC memory caches keep at most {} s idle, \
             windows kept to their budget, the staging cap hard, kept big blocks given back, mimalloc collected",
            mb(measure),
            mb(own),
            mb(pictures),
            mb(aim),
            mb(measure - aim.min(measure)),
            aim_idle_for(level).unwrap_or(0) / 1000,
        );
    }
    let Some(book) = book.as_mut() else {
        return;
    };
    book.most = book.most.max(measure);
    let windows = crate::shadow::windows_let_go_bytes().saturating_sub(book.windows_from);
    let staging = crate::texture::let_go()[1].saturating_sub(book.staging_from);
    if level == 0 {
        tracing::info!(
            "RAM aim (MUD_RAM_AIM_MB) left: {} MB, under the aim of {} MB by {} MB, after {} s over it (at most {} MB); \
             given back meanwhile: windows {} MB, staging kept for refreshes {} MB, kept big blocks {} MB, mimalloc {} MB \
             (its collects {:.1} ms)",
            mb(measure),
            mb(aim),
            mb(aim.saturating_sub(measure)),
            now.saturating_sub(book.since) / 1000,
            mb(book.most),
            mb(windows),
            mb(staging),
            mb(book.big),
            mb(book.mimalloc),
            book.collect_us as f64 / 1000.0,
        );
        return;
    }
    // The heavy releases, here on the sweep's thread, rate-limited.
    if book.released == 0 || now >= book.released + AIM_RELEASE_EVERY_MS {
        book.released = now.max(1);
        book.big += crate::bigalloc::let_go_kept();
        let before = crate::bigalloc::mimalloc_memory().map_or(0, |m| m[0]);
        let began = std::time::Instant::now();
        crate::bigalloc::mimalloc_collect();
        book.collect_us += began.elapsed().as_micros() as u64;
        let after = crate::bigalloc::mimalloc_memory().map_or(0, |m| m[0]);
        book.mimalloc += before.saturating_sub(after);
    }
    if now >= book.said + AIM_SAY_EVERY_MS {
        book.said = now;
        let [_, staging_blocks] = crate::pool::memory();
        tracing::info!(
            "RAM aim (MUD_RAM_AIM_MB): {} MB (the private commit less the card's own memory {} MB, less F2's pictures {} MB), \
             over the aim of {} MB by {} MB, level {level} (idle {} s), {} s over it; given back since: windows {} MB, \
             staging kept for refreshes {} MB, kept big blocks {} MB, mimalloc {} MB (its collects {:.1} ms); staging blocks \
             now {staging_blocks} MB{}, spare scratch {} MB",
            mb(measure),
            mb(own),
            mb(pictures),
            mb(aim),
            mb(measure.saturating_sub(aim)),
            aim_idle_for(level).unwrap_or(0) / 1000,
            now.saturating_sub(book.since) / 1000,
            mb(windows),
            mb(staging),
            mb(book.big),
            mb(book.mimalloc),
            book.collect_us as f64 / 1000.0,
            if crate::pool::staging_over_cap() { " (over its cap)" } else { "" },
            mb(crate::host::ALIVE[4].load(Relaxed)),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIB: u64 = 1 << 30;

    /// `MUD_RAM_AIM_MB`: 19000 unless set (19000 by default since
    /// 2026-12-13: 17000 put the staging in hold mode and starved the
    /// inflate cache in the 20:02 drive; RAM 16.7 GB at 19000; the user's
    /// target is ≤20 GB), on by default since 2026-12-13 (the user's fast
    /// drive with the memory set: no collapse; the user: make what we have
    /// right now default); `0` or `off` turns it off.
    #[test]
    fn the_ram_aim_is_19000_mb_unless_given() {
        assert_eq!(AIM_DEFAULT_MB, 19_000);
        assert_eq!(aim_of(None), Some(19000 * MIB), "on by default");
        assert_eq!(aim_of(Some("")), Some(19000 * MIB));
        assert_eq!(aim_of(Some(" ")), Some(19000 * MIB));
        assert_eq!(aim_of(Some("16000")), Some(16000 * MIB));
        assert_eq!(aim_of(Some("0")), None);
        assert_eq!(aim_of(Some("off")), None);
        assert_eq!(aim_of(Some(" 17000 ")), Some(17000 * MIB), "the old default when given");
    }

    /// Over the aim the level grows with how far; it is left only 512 MB
    /// under the aim.
    #[test]
    fn the_ram_aim_levels_grow_with_the_overshoot_and_leave_under_it() {
        let aim = 17000 * MIB;
        assert_eq!(aim_level(0, aim, aim), 0);
        assert_eq!(aim_level(0, aim + 1, aim), 1);
        assert_eq!(aim_level(0, aim + GIB, aim), 1);
        assert_eq!(aim_level(0, aim + GIB + 1, aim), 2);
        assert_eq!(aim_level(1, aim + 2 * GIB + 1, aim), 3);
        // Back under it: held at the lightest until 512 MB under.
        assert_eq!(aim_level(3, aim, aim), 1);
        assert_eq!(aim_level(1, aim - 511 * MIB, aim), 1);
        assert_eq!(aim_level(1, aim - 512 * MIB, aim), 0);
        // Not entered from under it.
        assert_eq!(aim_level(0, aim - MIB, aim), 0);
    }

    /// The idle limit goes 10 s to 2 s, the windows' budget to half and the
    /// PC's windows to 1 GB as the level grows; nothing under the aim.
    #[test]
    fn the_ram_aim_tightens_with_its_level() {
        assert_eq!(aim_idle_for(0), None);
        assert_eq!([1, 2, 3].map(aim_idle_for), [Some(10_000), Some(5_000), Some(2_000)]);
        assert_eq!(aim_windows_for(0, GIB), u64::MAX);
        assert_eq!([1, 2, 3].map(|l| aim_windows_for(l, GIB)), [GIB, GIB / 4 * 3, GIB / 2]);
        assert_eq!(aim_pc_windows_for(0), u64::MAX);
        assert_eq!([1, 2, 3].map(aim_pc_windows_for), [1536 * MIB, 1536 * MIB, 1024 * MIB]);
    }

    #[test]
    fn the_valve_engages_under_the_floor_and_lets_go_above_it_with_room() {
        let floor = 4 * GIB;
        assert!(!next_pressed(false, 5 * GIB, floor));
        assert!(!next_pressed(false, floor, floor));
        assert!(next_pressed(false, floor - 1, floor));
        // Engaged: stays so until 2 GiB above the floor.
        assert!(next_pressed(true, 5 * GIB, floor));
        assert!(next_pressed(true, 6 * GIB - 1, floor));
        assert!(!next_pressed(true, 6 * GIB, floor));
    }
}
