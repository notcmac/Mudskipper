//! Windows' "D3D Background Thread"s kept away from the title's cores
//! (`CMAC_DRIVER_THREADS_ASIDE=1`, off by default).
//!
//! Off, as it gains nothing on that PC: by turns within one flight
//! (`crate::turns`, 2026-12-26) the frames were as long either way, to a tenth
//! of a millisecond at full speed and a third of one with four cores, and the
//! slowest ones were no shorter with it.
//!
//! After pipelines are made or loaded, D3D12 has the card's driver compile some
//! of them again in play, on up to eight threads of its own. They run at the
//! lowest priority, but on every core: with an RTX 5070 Ti and a Ryzen 7
//! 9800X3D they took one and a half to two processors' time all through a
//! flight over the city (2026-12-26), and a core whose other hardware thread is
//! busy runs the title's thread on it slower. Turning them off
//! (`CMAC_D3D12_BG_MODE=no-work`) needs Windows' Developer Mode. Here they go
//! on with their work, on the processors the title's threads are not bound to
//! ([`crate::thread_hooks`]), or, where the title has them all, on the last
//! core. Nothing is bound on a processor with fewer than eight threads.
//!
//! Its priority is left alone (they are at the lowest already), the processors left over
//! beside the title's are ours.
//!
//! Streamline's flip tracker is quieted here too, by a switch of its own (`CMAC_QUIET_TRACKER=1`,
//! off by default) or as a trial by turns (`quiettracker` in `crate::turns`). It times the flips of
//! generated frames and spins with none to time. While no generator runs, nor is about to, it goes
//! to those same processors at the idle priority; once one is switched on in play it is back at its
//! own priority on every processor within [`GLANCE`]. On a processor with fewer than eight threads
//! only its priority changes. (Nothing is started where `CMAC_D3D12_BG_MODE=no-work` took effect,
//! `crate::driverwork`.)

use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const SWITCH: &str = "CMAC_DRIVER_THREADS_ASIDE";
const QUIET_SWITCH: &str = "CMAC_QUIET_TRACKER";
/// The name D3D12 gives its threads.
const NAME: &str = "D3D Background Thread";
/// Streamline's thread that times the flips of generated frames: it spins on a hardware thread of
/// its own, with frame generation off too.
const TRACKER: &str = "nv.sl.dlss_g.thread.flip-tracker";
/// Looks at this many seconds' distance for the first two minutes, as the
/// threads come with the first work; then rarely.
const OFTEN: Duration = Duration::from_secs(3);
const RARELY: Duration = Duration::from_secs(20);
const OFTEN_ROUNDS: u32 = 40;
/// How often the switch for the tracker asks whether frames are generated: two plain reads.
const GLANCE: Duration = Duration::from_millis(200);
/// Fewer processors than this, and nothing is bound.
const FEWEST: u32 = 8;

/// Whether the switch asks for it: off unless it says on.
fn on(value: Option<&str>) -> bool {
    value.map(str::trim).is_some_and(|v| ["1", "on", "true", "yes"].iter().any(|o| v.eq_ignore_ascii_case(o)))
}

/// Where the threads go, of the process's processors and those the title's
/// threads are bound to (0: to none): beside the title's, else the last two,
/// which are one core's where cores have two. `None` binds nothing.
fn place(process: u64, title: u64) -> Option<u64> {
    if process.count_ones() < FEWEST {
        return None;
    }
    let beside = process & !title;
    if title & process != 0 && beside.count_ones() >= 2 {
        return Some(beside);
    }
    let last = 1u64 << (63 - process.leading_zeros());
    let before = process & !last;
    Some(last | 1u64 << (63 - before.leading_zeros()))
}

/// The threads bound so far, and where: the processors aside, and all of the process's.
static BOUND: Mutex<Option<HashSet<u32>>> = Mutex::new(None);
static MASKS: OnceLock<(u64, u64)> = OnceLock::new();

/// The [`TRACKER`]s found, each with the priority it had.
static TRACKERS: Mutex<Vec<(u32, i32)>> = Mutex::new(Vec::new());

/// Puts the trackers on the last core, at the idle priority while no frame is generated; or
/// where they were.
fn place_trackers(aside: bool) {
    let Some(&(mask, process)) = MASKS.get() else { return };
    let idle = aside && crate::dlssfg::generating_now() == 0;
    let mut trackers = TRACKERS.lock().unwrap_or_else(|e| e.into_inner());
    // (One that ended may have left its number to another thread.)
    trackers.retain(|&(id, _)| crate::stall::name_of(id) == TRACKER);
    for &(id, own) in trackers.iter() {
        bind(id, if aside { mask } else { process });
        prioritise(id, if idle { windows_sys::Win32::System::Threading::THREAD_PRIORITY_IDLE } else { own });
    }
}

/// Whether the tracker has nothing to time: no generator runs or will (`effective`, true across a
/// menu's pause too), and none `generated` a frame of late.
fn nothing_to_time(effective: bool, generated: u32) -> bool {
    !effective && generated == 0
}

/// For `pause`, keeps the trackers aside while they have nothing to time. `aside` is where they
/// were put last, `None` for new ones.
fn quiet_for(pause: Duration, aside: &mut Option<bool>) {
    let until = Instant::now() + pause;
    while Instant::now() < until {
        let away = nothing_to_time(crate::dlssfg::generator_effective(), crate::dlssfg::generating_now());
        if *aside != Some(away) {
            place_trackers(away);
            // (Said when they move, not when new ones are left where they are.)
            if away || aside.is_some() {
                tracing::info!(
                    aside = away,
                    trackers = TRACKERS.lock().unwrap_or_else(|e| e.into_inner()).len(),
                    "driver threads: Streamline's flip tracker {} ({QUIET_SWITCH})",
                    if away { "set aside, no frame is generated" } else { "back in its place, frames are generated" }
                );
            }
            *aside = Some(away);
        }
        std::thread::sleep(GLANCE);
    }
}

/// Finds new trackers: how many.
fn find_trackers() -> usize {
    let mut trackers = TRACKERS.lock().unwrap_or_else(|e| e.into_inner());
    let before = trackers.len();
    for id in crate::stall::threads_of_ours() {
        if !trackers.iter().any(|&(known, _)| known == id) && crate::stall::name_of(id) == TRACKER {
            trackers.push((id, priority_of(id)));
        }
    }
    trackers.len() - before
}

/// For `crate::turns`: those bound go aside, or back everywhere, by whose turn it is.
pub(crate) fn turn() {
    if crate::turns::takes(crate::turns::Way::QuietTracker) {
        place_trackers(crate::turns::on(crate::turns::Way::QuietTracker));
    }
    let Some(&(aside, process)) = MASKS.get().filter(|_| crate::turns::takes(crate::turns::Way::DriverThreadsAside)) else { return };
    let mask = if crate::turns::on(crate::turns::Way::DriverThreadsAside) { aside } else { process };
    for &id in BOUND.lock().unwrap_or_else(|e| e.into_inner()).iter().flatten() {
        bind(id, mask);
    }
}

/// Starts the thread that looks for them. Called once, as the world is about
/// to show, where Windows did not turn the work off itself.
pub(crate) fn start() {
    let asked = on(std::env::var(SWITCH).ok().as_deref());
    let by_turns = crate::turns::takes(crate::turns::Way::DriverThreadsAside);
    let quiet_by_turns = crate::turns::takes(crate::turns::Way::QuietTracker);
    // (The trial by turns moves the tracker itself: not both.)
    let quiet = !quiet_by_turns && on(std::env::var(QUIET_SWITCH).ok().as_deref());
    if !asked && !by_turns && !quiet_by_turns && !quiet {
        return;
    }
    let (process, title) = (process_mask(), crate::thread_hooks::frame_mask());
    let room = place(process, title);
    if room.is_none() {
        tracing::info!(process = format_args!("{process:#x}"), "driver threads: left where they are, this processor has too few cores");
        if !quiet || process == 0 {
            return;
        }
    }
    let mask = room.unwrap_or(process);
    let _ = MASKS.set((mask, process));
    if quiet {
        tracing::info!(
            processors = format_args!("{mask:#x}"),
            of = format_args!("{process:#x}"),
            "driver threads: Streamline's flip tracker is set aside while no frame is generated ({QUIET_SWITCH})"
        );
    }
    let started = std::thread::Builder::new().name("cmac-aside".into()).spawn(move || {
        let mut aside = None;
        for round in 0u32.. {
            // (By turns they start where they were: [`turn`] moves them.)
            let mask = if asked && !by_turns { mask } else { process };
            let (new, all) = if asked || by_turns {
                let mut bound = BOUND.lock().unwrap_or_else(|e| e.into_inner());
                let bound = bound.get_or_insert_default();
                (bind_new(mask, bound), bound.len())
            } else {
                (0, 0)
            };
            if new != 0 {
                tracing::info!(
                    new,
                    all,
                    processors = format_args!("{mask:#x}"),
                    of = format_args!("{process:#x}"),
                    "driver threads: Windows' background compiler threads bound ({SWITCH})"
                );
            }
            if find_trackers() != 0 {
                tracing::info!("driver threads: Streamline's flip tracker found");
                aside = None;
            }
            let pause = if round < OFTEN_ROUNDS { OFTEN } else { RARELY };
            if quiet && !TRACKERS.lock().unwrap_or_else(|e| e.into_inner()).is_empty() {
                quiet_for(pause, &mut aside);
            } else {
                std::thread::sleep(pause);
            }
        }
    });
    if let Err(error) = started {
        tracing::warn!(%error, "driver threads: the thread that looks for them did not start");
    }
}

/// The processors this process may use, 0 where Windows does not say.
fn process_mask() -> u64 {
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessAffinityMask};
    let (mut process, mut system) = (0usize, 0usize);
    // SAFETY: two sized out values of our own process.
    if unsafe { GetProcessAffinityMask(GetCurrentProcess(), &mut process, &mut system) } == 0 { 0 } else { process as u64 }
}

/// Binds the threads of [`NAME`] not in `bound` yet to `mask`: how many.
fn bind_new(mask: u64, bound: &mut HashSet<u32>) -> usize {
    let mut new = 0;
    for id in crate::stall::threads_of_ours() {
        if bound.contains(&id) || !crate::stall::name_of(id).starts_with(NAME) {
            continue;
        }
        if let Some(done) = bind(id, mask) {
            new += usize::from(done);
            bound.insert(id);
        }
    }
    new
}

fn priority_of(id: u32) -> i32 {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{GetThreadPriority, OpenThread, THREAD_QUERY_LIMITED_INFORMATION};
    // SAFETY: a handle opened and closed here.
    unsafe {
        let thread = OpenThread(THREAD_QUERY_LIMITED_INFORMATION, 0, id);
        if thread.is_null() {
            return 0;
        }
        let priority = GetThreadPriority(thread);
        CloseHandle(thread);
        // (Its value for an error: as a new thread has.)
        if priority == i32::MAX { 0 } else { priority }
    }
}

fn prioritise(id: u32, priority: i32) {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenThread, SetThreadPriority, THREAD_SET_INFORMATION};
    // SAFETY: a handle opened and closed here, with the right the call asks for.
    unsafe {
        let thread = OpenThread(THREAD_SET_INFORMATION, 0, id);
        if !thread.is_null() {
            SetThreadPriority(thread, priority);
            CloseHandle(thread);
        }
    }
}

/// Binds one thread to `mask`: whether Windows did; `None` where it cannot be opened.
fn bind(id: u32, mask: u64) -> Option<bool> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        OpenThread, SetThreadAffinityMask, THREAD_QUERY_LIMITED_INFORMATION, THREAD_SET_INFORMATION,
    };
    // SAFETY: a handle opened and closed here, with the rights the call asks for.
    unsafe {
        let thread = OpenThread(THREAD_SET_INFORMATION | THREAD_QUERY_LIMITED_INFORMATION, 0, id);
        if thread.is_null() {
            return None;
        }
        let done = SetThreadAffinityMask(thread, mask as usize) != 0;
        CloseHandle(thread);
        Some(done)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_off_unless_asked_for() {
        for value in [None, Some(""), Some("0"), Some("off")] {
            assert!(!on(value), "{value:?}");
        }
        for value in ["1", " on ", "TRUE", "yes"] {
            assert!(on(Some(value)), "{value}");
        }
    }

    #[test]
    fn they_go_beside_the_title_or_to_the_last_core() {
        // Eight cores of one kind, two threads each, the title on all of them.
        assert_eq!(place(0xffff, 0), Some(0xc000));
        assert_eq!(place(0xffff, 0xffff), Some(0xc000));
        // Two complexes, the title on the first with its cache.
        assert_eq!(place(0xffff_ffff, 0xffff), Some(0xffff_0000));
        // The title on the second.
        assert_eq!(place(0xffff_ffff, 0xffff_0000), Some(0xffff));
        // Sixteen threads on fast cores, eight slow ones beside them.
        assert_eq!(place(0xff_ffff, 0xffff), Some(0xff_0000));
        // One processor left over is no room for them.
        assert_eq!(place(0x1ff, 0xff), Some(0x180));
        // All 64.
        assert_eq!(place(u64::MAX, 0), Some(0xc000_0000_0000_0000));
    }

    #[test]
    fn the_tracker_is_set_aside_only_with_nothing_to_time() {
        assert!(nothing_to_time(false, 0));
        // Switched on, before its first frame and across a menu's pause.
        assert!(!nothing_to_time(true, 0));
        // Switched off with its last frames still to be shown.
        assert!(!nothing_to_time(false, 1));
        assert!(!nothing_to_time(true, 3));
    }

    /// A thread of the tracker's name goes to the last core at the idle priority, and gets its own
    /// priority and every processor back.
    #[test]
    fn the_tracker_goes_aside_and_comes_back() {
        use windows_sys::Win32::System::Threading::{GetCurrentThreadId, THREAD_PRIORITY_ABOVE_NORMAL, THREAD_PRIORITY_IDLE};
        let process = process_mask();
        let _ = MASKS.set((place(process, 0).unwrap_or(process), process));
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let (said, id) = std::sync::mpsc::channel();
        let thread = std::thread::Builder::new()
            .name(TRACKER.into())
            .spawn(move || {
                // SAFETY: a plain query.
                said.send(unsafe { GetCurrentThreadId() }).unwrap();
                let _ = wait.recv();
            })
            .unwrap();
        let id = id.recv().unwrap();
        prioritise(id, THREAD_PRIORITY_ABOVE_NORMAL);
        assert!(find_trackers() >= 1);
        place_trackers(true);
        assert_eq!(priority_of(id), THREAD_PRIORITY_IDLE);
        place_trackers(false);
        assert_eq!(priority_of(id), THREAD_PRIORITY_ABOVE_NORMAL);
        TRACKERS.lock().unwrap().clear();
        drop(go);
        thread.join().unwrap();
    }

    #[test]
    fn a_small_processor_is_left_alone() {
        assert_eq!(place(0, 0), None);
        assert_eq!(place(0x3f, 0), None);
        assert_eq!(place(0x7f, 0xf), None);
        // Four cores with two threads each: the last core.
        assert_eq!(place(0xff, 0), Some(0xc0));
    }

    /// A thread of that name is found and bound, one of another name is not, and neither twice.
    #[test]
    fn only_threads_of_that_name_are_bound() {
        use std::sync::mpsc::channel;
        let process = process_mask();
        let Some(mask) = place(process, 0) else { return };
        let mut held = Vec::new();
        for name in [NAME, "another thread"] {
            let (go, wait) = channel::<()>();
            let (said, id) = channel();
            let thread = std::thread::Builder::new()
                .name(name.into())
                .spawn(move || {
                    // SAFETY: a plain query.
                    said.send(unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() }).unwrap();
                    let _ = wait.recv();
                })
                .unwrap();
            held.push((id.recv().unwrap(), go, thread));
        }
        let mut bound = HashSet::new();
        assert!(bind_new(mask, &mut bound) >= 1);
        assert!(bound.contains(&held[0].0) && !bound.contains(&held[1].0));
        assert_eq!(bind_new(mask, &mut bound), 0);
        for (_, go, thread) in held {
            drop(go);
            thread.join().unwrap();
        }
    }
}