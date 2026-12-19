//! The graphics driver's shader cache files, mapped into the process, kept
//! out of its working set.
//!
//! From DropItLikeItsHot (RicerBoy/DropItLikeItsHot, larp-dilih, GPL-3.0-or-later)
//! d5e78d19, fbd2a3a4, 84779706 and 46fd9740, `crates/cmac-gpu/src/drivercache.rs`,
//! ported 2026-12-10: its state at 46fd9740 (1.2.2), without its memory line
//! (`CMAC_MEMORY_LINE`, `memline.rs`, off by default there) and without the
//! later quiet-time trims (`CMAC_DRIVER_CACHE_QUIET`, 1.3 RC4, written there from
//! another package's note; not taken). The thread is started from the frame
//! line's second (`Host`'s meter), as there.
//!
//! NVIDIA's driver maps its disk cache of compiled shaders
//! (`%LOCALAPPDATA%\NVIDIA\DXCache\*.nvph`) whole into the process, and the
//! pages it has read stay in the process's working set: in one run at 1440p,
//! views of 8 and 2 GB with 6.9 GB of them in memory, of a working set of
//! 17.5 GB, while the PC had under 1 GB available and paged the layer's own
//! memory out (hundreds of reads from disk a second). They are pages of a
//! file, shared, so a task manager's private column never shows them.
//!
//! The driver reads its whole cache file in at the start (5 of the 8 GB in
//! the first two minutes, stale entries of earlier shader builds included)
//! and afterwards only the entries of the pipelines it makes. So each view
//! is taken out of the working set once, at the first look that finds it,
//! and never again (unless the PC runs short, below): what the start-up read
//! and nothing used since leaves, and every page the driver reads after that
//! stays where it is. A thread of its own looks every [`every`] seconds (the
//! driver maps one of its files only once loading is under way).
//! `VirtualUnlock` on memory that is not locked takes the pages out. They are
//! clean pages of a file, never in the page file: they go to the standby
//! list, still in memory and counted as available, and one read again is a
//! soft fault (or a read of the cache file, if the system has reused it).
//! Pieces of [`PIECE`] bytes with a pause between keep page faults of other
//! threads from waiting on the working set's lock for long.
//!
//! `CMAC_DRIVER_CACHE_TRIM`: seconds between looks, 0 for none (default
//! [`DEFAULT_EVERY`]).
//!
//! The looks stop after the first [`LOOKS`] unless the pressure re-trim is on:
//! each look walks the address space, and a look every minute all session hung
//! the game for seconds there (its 1.2; 46fd9740 went back to the first five).
//! While the PC has less than `CMAC_DRIVER_CACHE_PRESSURE_MB` available
//! (default [`DEFAULT_LOW_MB`], 0 never), every view is taken out again at
//! each look: those pages are the cheapest the system can have back (clean, a
//! soft fault if read again), where left in the working set the system trims
//! the layer's and the title's own pages beside them and reads them back from
//! the page file.
//!
//! Merged with vodka's version of the same module (skuza-oss/vodka,
//! GPL-3.0-or-later, `crates/cmac-gpu/src/drivercache.rs` at ed07de8 and
//! b766927), 2026-12-10: the walk of the address space skips each
//! allocation whole in a few queries ([`skip_allocation`]: the title's
//! reservations are tens of thousands of regions, and a region-by-region walk
//! took tens of seconds of a core there), views under 4 MiB are not asked
//! their file's name, the thread runs at the idle priority and rests a
//! millisecond every 128 allocations, and each piece is taken out only while
//! its range is still a view of the driver's cache ([`take_out`]). Our
//! switches, defaults and look count stay as they were.

use std::time::Duration;

const DEFAULT_EVERY: u64 = 60;
/// Looks after which a view found new is said to be mapped late, and after
/// which the looks stop (unless the pressure re-trim is on).
const LOOKS: u32 = 5;
/// Available memory under which views are taken out again, in MB.
// 0 = off by default: in larp-dilih 1.2 (3072) the re-trim each minute under
// memory pressure made the driver page its cache back in, hanging the game
// for seconds (49d9a7c).
const DEFAULT_LOW_MB: u64 = 0;
const PIECE: usize = 64 << 20;
/// The system's page (vodka's [`skip_allocation`] aligns its probes to it).
const PAGE: usize = 4096;
/// Views smaller than this are not asked their file's name: the driver's
/// cache files it maps are gigabytes (vodka's `MIN_CACHE_REGION`, 2026-12-10).
const MIN_CACHE_VIEW: usize = 4 << 20;

/// Seconds between looks, 0 for none.
fn every() -> u64 {
    std::env::var("CMAC_DRIVER_CACHE_TRIM")
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(DEFAULT_EVERY)
}

/// `CMAC_DRIVER_CACHE_PRESSURE_MB`: available MB under which every view is
/// taken out again at each look, 0 for never.
fn low_mb() -> u64 {
    std::env::var("CMAC_DRIVER_CACHE_PRESSURE_MB")
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(DEFAULT_LOW_MB)
}

/// Whether the views are taken out again: the PC has under `low_mb`
/// available (and `low_mb` is not 0).
fn short_of_memory(available: u64, low_mb: u64) -> bool {
    low_mb != 0 && available < low_mb << 20
}

/// Whether a mapped file is the driver's shader cache, by its path as the
/// system gives it (`\Device\HarddiskVolume3\Users\...\NVIDIA\DXCache\x.nvph`).
fn is_driver_cache(path: &str) -> bool {
    path.to_ascii_lowercase().contains("\\nvidia\\dxcache\\")
}

/// Starts the thread once (the frame line's second calls this).
pub(crate) fn second() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        let every = every();
        if every == 0 {
            tracing::info!(
                "driver shader cache: left in the working set (CMAC_DRIVER_CACHE_TRIM=0)"
            );
            return;
        }
        let _ = std::thread::Builder::new()
            .name("cmac driver cache trim".into())
            .spawn(move || run(every));
    });
}

fn run(every: u64) {
    // From vodka (skuza-oss/vodka, GPL-3.0-or-later): the walks and the takes out
    // at the idle priority, so they never wait the title's or the host's threads
    // on a processor of few cores (2026-12-10).
    {
        use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_IDLE};
        // SAFETY: this thread's own pseudo handle.
        unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_IDLE) };
    }
    let low_mb = low_mb();
    let mut done = Vec::new();
    let mut looks = 0u32;
    loop {
        // A look comes early when the PC's free memory stays under vodka's
        // floor for two seconds running ([`wait_for_pressure`]).
        let early = wait_for_pressure(Duration::from_secs(every), Duration::from_secs(1), std::thread::sleep, || {
            physical_pressure(crate::host::available_physical_ram())
        });
        looks = looks.saturating_add(1);
        let found = find();
        let views = fresh(found.clone(), &done);
        let available = crate::host::available_physical_ram().unwrap_or(u64::MAX);
        if early {
            tracing::info!(look = looks, available_mb = available >> 20, "driver shader cache: look taken early, the PC is short of free memory");
        }
        // Under that pressure before the world (the startup compile), the views
        // taken out already go again too: the driver reads its cache in at the
        // start, and what it read since is the cheapest memory the system can
        // have back (vodka v0.8.1's startup pressure pass).
        let retrim = early && crate::pipeline::startup_active();
        let (views, again) = if (views.is_empty() && short_of_memory(available, low_mb)) || (retrim && !found.is_empty()) {
            (found, true)
        } else {
            (views, false)
        };
        if !views.is_empty() {
            let before = working_set();
            // (A view whose range stopped being the cache's while it was taken out
            // is looked at again next time: vodka's check, 2026-12-10.)
            let mut skipped = 0;
            for &(base, len) in &views {
                let missed = take_out(base, len, Duration::from_millis(2), |at, n| {
                    still_view(base, at)
                        && still_view(base, at + n - 1)
                        && mapped_path(at).is_some_and(|p| is_driver_cache(&p))
                });
                skipped += missed;
                if missed == 0 && !again {
                    done.push(base);
                }
            }
            let after = working_set();
            let mb = |b: u64| b >> 20;
            if again {
                tracing::info!(
                    "driver shader cache: the PC has {} MB available (under CMAC_DRIVER_CACHE_PRESSURE_MB {low_mb}): {} views of {} MB taken out of the working set again; the working set {} -> {} MB; pieces skipped as the range was no longer that view {skipped}",
                    mb(available),
                    views.len(),
                    mb(views.iter().map(|v| v.1 as u64).sum()),
                    mb(before),
                    mb(after),
                );
            } else {
                tracing::info!(
                    "driver shader cache: {} views of {} MB taken out of the working set once{}; the working set {} -> {} MB; pieces skipped as the range was no longer that view {skipped}",
                    views.len(),
                    mb(views.iter().map(|v| v.1 as u64).sum()),
                    if looks > LOOKS { " (mapped late)" } else { "" },
                    mb(before),
                    mb(after),
                );
            }
        }
        // Each look walks the address space (`find`) while the title maps and
        // unmaps memory: in larp-dilih 1.2, looking every minute all session
        // hung the game for seconds each minute. As in its 1.1 and 1.2.2, look
        // only during the first LOOKS, unless the pressure re-trim was asked for.
        if looks >= LOOKS && low_mb == 0 {
            break;
        }
    }
}

/// Free physical memory under which a look is taken early: vodka v0.8.1's
/// floor for its kept pipelines (`PRELOAD_DRAWN_FLOOR_BYTES`, 2 GiB).
const PRESSURE_FLOOR: u64 = 2 << 30;

/// Whether the PC is short of free physical memory ([`PRESSURE_FLOOR`]); a
/// reading Windows did not give is not.
fn physical_pressure(available: Option<u64>) -> bool {
    available.is_some_and(|n| n < PRESSURE_FLOOR)
}

/// Waits `remaining` in `step`s, taking a `sample` after each; returns `true`
/// at once when two samples running are short of memory. NVIDIA's mapped
/// cache can take the PC's physical memory long before the next look: in
/// one run on a 31 GB PC the free memory fell to 1 GB 20 s into the start,
/// and the first look came two minutes later. From vodka v0.8.1
/// (skuza-oss/vodka, GPL-3.0-or-later, `larp-gpu` `drivercache.rs`,
/// `wait_for_pressure`), ported 2026-12-19.
fn wait_for_pressure(
    mut remaining: Duration,
    step: Duration,
    mut sleep: impl FnMut(Duration),
    mut sample: impl FnMut() -> bool,
) -> bool {
    let mut low = false;
    while remaining > step {
        sleep(step);
        remaining -= step;
        let now = sample();
        if low && now {
            return true;
        }
        low = now;
    }
    sleep(remaining);
    false
}

#[cfg(test)]
#[test]
fn a_look_comes_early_after_two_short_samples_running() {
    let s = Duration::from_secs(1);
    let mut slept = Duration::ZERO;
    let mut samples = [false, true, false, true, true].into_iter();
    assert!(wait_for_pressure(Duration::from_secs(60), s, |d| slept += d, || samples.next().unwrap_or(false)));
    assert_eq!(slept, Duration::from_secs(5));
    let mut slept = Duration::ZERO;
    assert!(!wait_for_pressure(Duration::from_secs(60), s, |d| slept += d, || false));
    assert_eq!(slept, Duration::from_secs(60), "the whole interval otherwise");
    assert!(physical_pressure(Some(1 << 30)));
    assert!(!physical_pressure(Some(3 << 30)));
    assert!(!physical_pressure(None));
}

/// The views of `found` whose base is not among those taken out already.
fn fresh(found: Vec<(usize, usize)>, done: &[usize]) -> Vec<(usize, usize)> {
    found.into_iter().filter(|v| !done.contains(&v.0)).collect()
}

/// The region at `at` (vodka's `query`, 2026-12-10).
fn query(at: usize) -> Option<windows_sys::Win32::System::Memory::MEMORY_BASIC_INFORMATION> {
    use windows_sys::Win32::System::Memory::{MEMORY_BASIC_INFORMATION, VirtualQuery};
    // SAFETY: plain data filled in by the query.
    let mut m: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: a valid out pointer of the right size.
    (unsafe { VirtualQuery(at as *const _, &mut m, size_of_val(&m)) } != 0).then_some(m)
}

/// The name of the file mapped at `at`, as the system gives it (vodka's
/// `mapped_path`, 2026-12-10).
fn mapped_path(at: usize) -> Option<String> {
    use windows_sys::Win32::System::ProcessStatus::K32GetMappedFileNameW;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut name = [0u16; 1024];
    // SAFETY: our own process; `name` holds that many characters.
    let n = unsafe { K32GetMappedFileNameW(GetCurrentProcess(), at as *const _, name.as_mut_ptr(), name.len() as u32) };
    (n > 0 && (n as usize) < name.len()).then(|| String::from_utf16_lossy(&name[..n as usize]))
}

/// The end of the allocation of base `alloc_base` that goes on at `from`, in
/// a few queries: steps from 64 KiB doubling to 1 GiB while the regions are
/// still the allocation's, then halves back between the last of them and the
/// first that is not. From vodka (skuza-oss/vodka, GPL-3.0-or-later),
/// `skip_allocation`, ported 2026-12-10: a walk region by region crossed the
/// tens of thousands of regions of the title's reservations at each look.
fn skip_allocation(alloc_base: usize, from: usize) -> usize {
    let ours = |at: usize| query(at).filter(|m| m.AllocationBase as usize == alloc_base);
    let mut lo = from;
    let mut step = 64usize << 10;
    let mut hi = None;
    while let Some(probe) = lo.checked_add(step) {
        if let Some(m) = ours(probe) {
            lo = (m.BaseAddress as usize).saturating_add(m.RegionSize);
            step = step.saturating_mul(2).min(1 << 30);
        } else {
            hi = Some(probe);
            break;
        }
    }
    let Some(mut hi) = hi else { return lo };
    while lo < hi {
        let mid = (lo + (hi - lo) / 2) & !(PAGE - 1);
        if mid <= lo {
            if let Some(m) = ours(lo) {
                lo = (m.BaseAddress as usize).saturating_add(m.RegionSize);
            }
            break;
        }
        if let Some(m) = ours(mid) {
            lo = (m.BaseAddress as usize).saturating_add(m.RegionSize);
        } else {
            hi = mid;
        }
    }
    lo
}

/// Whether `at` still lies in a mapped view of allocation base `base`
/// (vodka's `still_view`, 2026-12-10).
fn still_view(base: usize, at: usize) -> bool {
    query(at).is_some_and(|m| {
        m.Type == windows_sys::Win32::System::Memory::MEM_MAPPED && m.AllocationBase as usize == base
    })
}

/// The views of the driver's shader cache in the process: base and length.
/// (The walk is vodka's, 2026-12-10: an allocation is skipped whole
/// ([`skip_allocation`]), a view's length is found before its file's name is
/// asked, and the thread rests a millisecond every 128 steps.)
fn find() -> Vec<(usize, usize)> {
    use windows_sys::Win32::System::Memory::MEM_MAPPED;
    let mut views = Vec::new();
    let mut at = 0usize;
    let mut steps = 0u32;
    while let Some(m) = query(at) {
        let base = m.BaseAddress as usize;
        let alloc = m.AllocationBase as usize;
        let mut next = base.checked_add(m.RegionSize);
        if m.Type == MEM_MAPPED && alloc == base {
            // One entry per view: its first region (a view's regions share its allocation base).
            let len = view_len(base);
            if len >= MIN_CACHE_VIEW && mapped_path(base).is_some_and(|p| is_driver_cache(&p)) {
                views.push((base, len));
            }
            if len > 0 {
                next = base.checked_add(len);
            }
        } else if alloc != 0 {
            // The rest of this allocation (a view's later regions, or a reservation's).
            let end = skip_allocation(alloc, base.saturating_add(m.RegionSize));
            if end > base {
                next = Some(end);
            }
        }
        steps = steps.wrapping_add(1);
        if steps.is_multiple_of(128) {
            std::thread::sleep(Duration::from_millis(1));
        }
        match next {
            Some(n) if n > at => at = n,
            _ => break,
        }
    }
    views
}

/// The length of the view at `base`: its regions while they share it as
/// their allocation base (in a few queries, [`skip_allocation`]; vodka's,
/// 2026-12-10); 0 where `base` starts no allocation.
fn view_len(base: usize) -> usize {
    let Some(m) = query(base).filter(|m| m.AllocationBase as usize == base) else { return 0 };
    skip_allocation(base, (m.BaseAddress as usize).saturating_add(m.RegionSize)).saturating_sub(base)
}

/// Takes `[base, base + len)` out of the working set, [`PIECE`] bytes at a
/// time with `pause` between, each piece only while `still(at, n)` says its
/// range is still the view's; returns the pieces skipped (vodka's check,
/// 2026-12-10: the driver may unmap a view between the look and the take).
fn take_out(base: usize, len: usize, pause: Duration, still: impl Fn(usize, usize) -> bool) -> u64 {
    use windows_sys::Win32::System::Memory::VirtualUnlock;
    let mut at = base;
    let end = base + len;
    while at < end {
        let n = PIECE.min(end - at);
        if !still(at, n) {
            return (end - at).div_ceil(PIECE) as u64;
        }
        // SAFETY: a view of the process's own, checked just above; on memory that is
        // not locked the call fails with ERROR_NOT_LOCKED and has taken the pages out
        // of the working set.
        unsafe { VirtualUnlock(at as *const _, n) };
        at += n;
        std::thread::sleep(pause);
    }
    0
}

/// The process's working set in bytes.
fn working_set() -> u64 {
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
    c.WorkingSetSize as u64
}

/// Its tests, from larp-dilih (d5e78d19, fbd2a3a4, 84779706; ported 2026-12-10).
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_view_is_taken_out_once() {
        let found = vec![(0x1000_0000, 8 << 30), (0x9000_0000, 2 << 30)];
        assert_eq!(fresh(found.clone(), &[]), found);
        assert_eq!(
            fresh(found.clone(), &[0x1000_0000]),
            vec![(0x9000_0000, 2 << 30)]
        );
        assert!(fresh(found, &[0x1000_0000, 0x9000_0000]).is_empty());
    }

    #[test]
    fn views_are_taken_out_again_only_when_short() {
        assert!(short_of_memory(2 << 30, 3072));
        assert!(!short_of_memory(4 << 30, 3072));
        assert!(!short_of_memory(0, 0));
    }

    #[test]
    fn names_the_driver_cache() {
        assert!(is_driver_cache(
            r"\Device\HarddiskVolume3\Users\x\AppData\Local\NVIDIA\DXCache\408da91c99a368bd.nvph"
        ));
        assert!(is_driver_cache(
            r"\Device\HarddiskVolume3\Users\x\AppData\Local\NVIDIA\DxCache\0002a91c.nvph"
        ));
        assert!(!is_driver_cache(
            r"\Device\HarddiskVolume3\Users\x\AppData\Local\D3DSCache\31ef\a.dxcache-shm"
        ));
        assert!(!is_driver_cache(
            r"\Device\HarddiskVolume3\Windows\System32\locale.nls"
        ));
    }

    /// A touched view of a section is in the working set, and out of it
    /// after `take_out`; its bytes stay readable.
    #[test]
    fn takes_a_view_out_of_the_working_set() {
        use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::System::Memory::{
            CreateFileMappingW, FILE_MAP_WRITE, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile,
            PAGE_READWRITE, UnmapViewOfFile,
        };
        use windows_sys::Win32::System::ProcessStatus::K32QueryWorkingSetEx;
        use windows_sys::Win32::System::Threading::GetCurrentProcess;
        const LEN: usize = 8 << 20;
        let resident = |base: usize| {
            let mut q: Vec<[usize; 2]> = (0..LEN / 4096).map(|i| [base + i * 4096, 0]).collect();
            // SAFETY: our own process; `q` holds that many entries of two words.
            assert!(
                unsafe {
                    K32QueryWorkingSetEx(
                        GetCurrentProcess(),
                        q.as_mut_ptr().cast(),
                        (q.len() * 16) as u32,
                    )
                } != 0
            );
            q.iter().filter(|e| e[1] & 1 != 0).count()
        };
        // SAFETY: a section of ours, mapped, written, read and unmapped here.
        unsafe {
            let section = CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                std::ptr::null(),
                PAGE_READWRITE,
                0,
                LEN as u32,
                std::ptr::null(),
            );
            assert!(!section.is_null());
            let view = MapViewOfFile(section, FILE_MAP_WRITE, 0, 0, LEN).Value as *mut u8;
            assert!(!view.is_null());
            for i in (0..LEN).step_by(4096) {
                view.add(i).write(i as u8 | 1);
            }
            let base = view as usize;
            assert_eq!(resident(base), LEN / 4096);
            assert_eq!(view_len(base), LEN);
            // (The range check is vodka's, 2026-12-10; a section of no file has no
            // name, so only the view is checked here.)
            let still = |at: usize, n: usize| still_view(base, at) && still_view(base, at + n - 1);
            assert_eq!(take_out(base, LEN, Duration::ZERO, still), 0);
            assert!(
                resident(base) < LEN / 4096 / 8,
                "{} pages still in the working set",
                resident(base)
            );
            assert!(
                (0..LEN)
                    .step_by(4096)
                    .all(|i| view.add(i).read() == i as u8 | 1)
            );
            UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: view.cast() });
            CloseHandle(section);
            // A view no longer there is skipped whole, nothing taken out.
            assert_eq!(take_out(base, LEN, Duration::ZERO, still), LEN.div_ceil(PIECE) as u64);
        }
    }

    /// An allocation of many regions is skipped to its end, and only to its
    /// end ([`skip_allocation`], from vodka, 2026-12-10).
    #[test]
    fn an_allocation_of_many_regions_is_skipped_whole() {
        use windows_sys::Win32::System::Memory::{
            MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_NOACCESS, PAGE_READWRITE, VirtualAlloc, VirtualFree,
        };
        const LEN: usize = 16 << 20;
        // SAFETY: a reservation of ours, committed in part, released here.
        unsafe {
            // (What follows it is free or another allocation: of another base
            // either way, so its end is where the walk must stop.)
            let base = VirtualAlloc(std::ptr::null(), LEN, MEM_RESERVE, PAGE_NOACCESS) as usize;
            assert_ne!(base, 0);
            // Every other 64 KiB committed: 256 regions and more in the reservation.
            for at in (base..base + LEN).step_by(128 << 10) {
                assert!(!VirtualAlloc(at as *const _, 64 << 10, MEM_COMMIT, PAGE_READWRITE).is_null());
            }
            assert_eq!(skip_allocation(base, base + (64 << 10)), base + LEN);
            assert_eq!(view_len(base), LEN);
            assert_eq!(view_len(base + (64 << 10)), 0);
            assert_ne!(VirtualFree(base as *mut _, 0, MEM_RELEASE), 0);
        }
    }
}
