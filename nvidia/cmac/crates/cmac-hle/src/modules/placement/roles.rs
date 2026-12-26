//! The title's threads at the priority their part of a frame needs on a PC.
//!
//! The title asks for its job workers at the highest level and for the threads that record and
//! submit the frame below them: right on a console, where each has a core of its own. On a PC they
//! share cores, and a job worker Windows has just woken then runs before the thread the frame
//! waits for. Here the recording workers and the render thread get the highest level, and the job
//! workers the normal one. The audio mixer, which starts at the same routine as the job workers
//! and asks for the time-critical level, keeps it; so does every other thread keep what it asks.
//! The cap for small processors (`CMAC_TITLE_PRIORITY_MAX`) is applied after this.
//!
//! `CMAC_THREAD_ROLES` (`0`, `off`, `false` or `no` turns it off: every thread as the title asks)
//! and `CMAC_JOB_PRIO` (the job workers' level, -2 to 2; 0). The places are build 1.0.2.1's; in
//! another build no thread starts at them.
//!
//! On by default since 2026-12-22 (the owner: everything on), as in the source; no measured pair of
//! runs yet. What the source's order rests on is not so here (review, 2026-12-22):
//! - there the storage workers run below normal, so job workers at normal stay above them (its
//!   comment at `SetThreadPriority`: "remaining above dstorage/pipelines (7)"); ours run at normal
//!   (`dstorage::worker_priority`: below normal starved streaming), level with the job workers;
//! - there four threads translate the recorded drawing on 16 processors (its `list/thin.rs`
//!   `threads_for`); here up to eight, above normal on demand, which nine threads at the highest
//!   level would run before;
//! - `apps/cmac` `subrender::schedule` keeps recording work a step below the audio workers on
//!   purpose (`SUBRENDER_BOOST_PRIORITY`), and the source places its mixer by a scheme of its own
//!   (`audio/scheduling.rs`) that is not here.
//!
//! `CMAC_OPT_RECORD_PRIORITY` (larpcity #3751) is the recording half alone, opt-in as well.
//!
//! Credits. Ported from LARP More Better v0.8.1 (commit 82a3657, GPL-3.0-or-later),
//! `crates/larp-hle/src/modules/placement.rs` (`record_thread_entry`, `SetThreadPriority`). Its
//! default is on, as here. Ours: the switch for the whole, the start routine is read before the
//! thread is made (it frees that block itself), a handle used again forgets its old thread, and the
//! tests. 2026-12-22.
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Mutex, OnceLock};

/// The title's thread-start wrapper; its parameter is `[routine, argument, handle]`.
const WRAPPER: usize = 0x221_5ea0;
/// The workers that record the frame.
const RECORDING: usize = 0x43c_4140;
/// The render thread; the first goes straight on to the second.
const RENDER: [usize; 2] = [0x23c_efb0, 0x23c_efe0];
/// The job workers, and the audio mixer, told apart by the level they ask for.
const JOBS_AND_MIXER: usize = 0x221_c1f0;
/// `THREAD_PRIORITY_HIGHEST`.
const HIGHEST: i32 = 2;

/// Where the title's threads start, by handle.
static STARTS: Mutex<Option<HashMap<usize, usize>>> = Mutex::new(None);

/// The job workers' level, or `None` where the whole is turned off (`CMAC_THREAD_ROLES`).
fn jobs_level(roles: Option<&str>, jobs: Option<&str>) -> Option<i32> {
    if roles.is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no")) {
        return None;
    }
    Some(jobs.and_then(|v| v.trim().parse::<i32>().ok()).unwrap_or(0).clamp(-2, 2))
}

fn jobs() -> Option<i32> {
    static JOBS: OnceLock<Option<i32>> = OnceLock::new();
    *JOBS.get_or_init(|| {
        let level = jobs_level(
            std::env::var("CMAC_THREAD_ROLES").ok().as_deref(),
            std::env::var("CMAC_JOB_PRIO").ok().as_deref(),
        );
        match level {
            Some(jobs) => tracing::info!(
                jobs,
                "title threads: recording and render at the highest priority, job workers below them (CMAC_THREAD_ROLES, CMAC_JOB_PRIO)"
            ),
            None => tracing::info!(
                "title threads: each at the priority the title asks for (CMAC_THREAD_ROLES=0)"
            ),
        }
        level
    })
}

/// The routine behind the title's start wrapper, as an offset in its image. Before the thread is made.
pub(super) fn routine(start: *const c_void, parameter: *const c_void) -> Option<usize> {
    let base = crate::runtime::main_image()?;
    if parameter.is_null() || (start as usize).wrapping_sub(base) != WRAPPER {
        return None;
    }
    // SAFETY: the wrapper's own block, which the title has filled and no thread has taken yet.
    let routine = unsafe { parameter.cast::<usize>().read_unaligned() };
    Some(routine.wrapping_sub(base))
}

/// The thread `thread` was made and starts at `routine`.
pub(super) fn made(thread: *mut c_void, routine: Option<usize>) {
    if thread.is_null() {
        return;
    }
    // sc-everything-14: the core meter follows the thread by role (`CMAC_AMD_CORE_METER`, AMD
    // cards only, off by default: one switch check and nothing else).
    if let Some(routine) = routine {
        cmac_gpu::amd_speed::registry::core_meter::thread_made(thread, meter_role(routine));
    }
    // sc-everything-06: the title's sleeps by the sleeping thread's role (`CMAC_AMD_HIRES_SLEEP`
    // or the role tag, AMD cards only, off by default: two switch checks and nothing else).
    cmac_gpu::amd_speed::registry::title_sleep::thread_made(thread, routine.map(meter_role));
    let mut starts = STARTS.lock().unwrap_or_else(|e| e.into_inner());
    match routine {
        Some(routine) => {
            starts.get_or_insert_with(HashMap::new).insert(thread as usize, routine);
        }
        None => {
            if let Some(starts) = starts.as_mut() {
                starts.remove(&(thread as usize));
            }
        }
    }
}

/// The core meter's role of a thread that starts at `routine` (sc-everything-14). Pure.
fn meter_role(routine: usize) -> cmac_gpu::amd_speed::registry::core_meter::Role {
    use cmac_gpu::amd_speed::registry::core_meter::Role;
    match routine {
        RECORDING => Role::Recording,
        r if RENDER.contains(&r) => Role::Render,
        JOBS_AND_MIXER => Role::Jobs,
        _ => Role::Other,
    }
}

/// The level a thread that starts at `routine` gets when it asks for `asked`.
fn level(routine: usize, asked: i32, jobs: i32) -> i32 {
    match routine {
        RECORDING if asked < HIGHEST => HIGHEST,
        r if RENDER.contains(&r) && asked < HIGHEST => HIGHEST,
        JOBS_AND_MIXER if asked == HIGHEST => jobs,
        _ => asked,
    }
}

/// The level for the title's `SetThreadPriority(thread, asked)`.
pub(super) fn priority(thread: *mut c_void, asked: i32) -> i32 {
    let Some(jobs) = jobs() else { return asked };
    let routine =
        STARTS.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|s| s.get(&(thread as usize)).copied());
    let Some(routine) = routine else { return asked };
    let given = level(routine, asked, jobs);
    if given != asked {
        tracing::info!(
            start = format_args!("title+{routine:#x}"),
            from = asked,
            to = given,
            "title threads: priority changed for a PC"
        );
    }
    given
}

#[cfg(test)]
mod tests {
    use super::*;

    /// On until turned off (2026-12-22): only the words for off leave every thread as the title
    /// asks, whatever the job level says.
    #[test]
    fn on_unless_turned_off_and_then_normal_job_workers() {
        for off in ["0", " OFF ", "false", "no"] {
            assert_eq!(jobs_level(Some(off), None), None, "{off:?}");
            assert_eq!(jobs_level(Some(off), Some("1")), None, "{off:?} with a job level");
        }
        for on in [None, Some(""), Some("1"), Some(" ON "), Some("true"), Some("Yes")] {
            assert_eq!(jobs_level(on, None), Some(0), "{on:?}");
        }
        assert_eq!(jobs_level(Some("1"), Some(" 1 ")), Some(1));
        assert_eq!(jobs_level(Some("1"), Some("99")), Some(2));
        assert_eq!(jobs_level(Some("1"), Some("-9")), Some(-2));
        assert_eq!(jobs_level(Some("1"), Some("fast")), Some(0));
    }

    /// With the roles on, no thread of the three kinds ends below a job worker, whatever level
    /// the job workers are given, and nothing is ever lowered but the job workers.
    #[test]
    fn the_frames_threads_never_end_below_the_job_workers() {
        for jobs in -2..=2 {
            let job = level(JOBS_AND_MIXER, HIGHEST, jobs);
            assert_eq!(job, jobs);
            for start in [RECORDING, RENDER[0], RENDER[1]] {
                for asked in [-2, -1, 0, 1, 2, 15] {
                    let given = level(start, asked, jobs);
                    assert!(given >= asked && given >= job, "{start:#x} asked {asked}, jobs {jobs}: {given}");
                }
            }
        }
    }

    #[test]
    fn the_frames_threads_run_before_the_job_workers_and_the_mixer_keeps_its_level() {
        for asked in [0, 1] {
            assert_eq!(level(RECORDING, asked, 0), 2);
            assert_eq!(level(RENDER[0], asked, 0), 2);
            assert_eq!(level(RENDER[1], asked, 0), 2);
        }
        assert_eq!(level(JOBS_AND_MIXER, 2, 0), 0);
        assert_eq!(level(JOBS_AND_MIXER, 2, 1), 1);
        assert_eq!(level(JOBS_AND_MIXER, 15, 0), 15, "the mixer");
        assert_eq!(level(RECORDING, 15, 0), 15);
        assert_eq!(level(0x1234, 2, 0), 2, "a thread we do not know");
    }

    /// sc-everything-14: each start has its meter role, and with `CMAC_AMD_CORE_METER` unset a
    /// thread made is followed as before (the start map) and the meter copies nothing.
    #[test]
    fn the_core_meter_roles_and_its_off_path() {
        use cmac_gpu::amd_speed::registry::core_meter::{CORE_METER, Role, SWITCH};
        assert_eq!(meter_role(RECORDING), Role::Recording);
        assert_eq!(meter_role(RENDER[0]), Role::Render);
        assert_eq!(meter_role(RENDER[1]), Role::Render);
        assert_eq!(meter_role(JOBS_AND_MIXER), Role::Jobs);
        assert_eq!(meter_role(0x1234), Role::Other);
        assert!(std::env::var_os(CORE_METER).is_none());
        assert!(!SWITCH.on());
        let handle = 0x7fff_0030_usize as *mut c_void;
        made(handle, Some(RENDER[0]));
        assert_eq!(STARTS.lock().unwrap().as_ref().and_then(|s| s.get(&(handle as usize)).copied()), Some(RENDER[0]));
        made(handle, None);
    }

    #[test]
    fn a_handle_used_again_forgets_its_old_thread() {
        let handle = 0x7fff_0010_usize as *mut c_void;
        let start = |h: *mut c_void| STARTS.lock().unwrap().as_ref().and_then(|s| s.get(&(h as usize)).copied());
        made(handle, Some(RECORDING));
        assert_eq!(start(handle), Some(RECORDING));
        made(handle, None);
        assert_eq!(start(handle), None);
        made(std::ptr::null_mut(), Some(RECORDING));
        assert_eq!(start(std::ptr::null_mut()), None);
    }
}
