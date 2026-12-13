//! Our line's thread on the processor (fps survey F1/F2, 2026-12-10): what
//! its work on each entry of the line ([`super::Work::go`] of a
//! [`super::Job`]) was, by kind, how much of that time the thread ran
//! (`QueryThreadCycleTime`), how much of it the submitting clock counts as
//! preparing (`crate::host::frame_clocks`: not its waits for the card), and
//! how much began on a slow core; and, with `MUD_LANE_CRITICAL=1`, that work
//! done at "time critical".
//!
//! Why: in the user's drives of 2026-12-10 (Tests 16b and 17) the line's
//! own work was the largest part of the slow frames (32-39 % of the worst
//! 1 % frames' excess; the largest part in 80 of 91 hitches of Test 16b),
//! 26-29 ms in frames of 45 ms and more, on its own over a 22 ms frame. In
//! the profile of play-20261128-170540 the submitting thread stood off the
//! processor 42 % of its time. `MUD_LANE_PRIORITY` (on) gives it "highest",
//! which is also the title's eight job workers' priority on the same fast
//! cores, so a worker that wakes (with the system's boost) takes the
//! processor from it. Nothing here changes what is drawn: only when our
//! thread runs.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// What our thread's work on an entry was.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Kind {
    /// A submission, or parts of several taken along.
    Submission = 0,
    /// A present.
    Present = 1,
    /// A signal, or a wait that was met.
    Other = 2,
}

/// Since the last frame-rate line, by [`Kind`]: the microseconds of the
/// work; the processor cycles the thread ran in it; the submitting clock's
/// microseconds in it; the microseconds of work begun on a slow core.
static GO: [[AtomicU64; 4]; 3] = [const { [const { AtomicU64::new(0) }; 4] }; 3];
const WALL: usize = 0;
const CYCLES: usize = 1;
const PREPARED: usize = 2;
const SLOW: usize = 3;

/// Whether our thread does its work on each entry at "time critical", and
/// goes back to the priority it had after it (`MUD_LANE_CRITICAL=1`; off by
/// default; A/B-able with `MUD_AB`). Two system calls an entry, some 15 a
/// frame. Above the title's job workers ("highest") and their boosts; at the
/// title's audio thread's level (its one processor is among the fast ones,
/// where the system then shares by turns).
pub(super) fn lane_critical() -> bool {
    static BIT: OnceLock<Result<bool, u32>> = OnceLock::new();
    match BIT.get_or_init(|| match crate::ab::bit("MUD_LANE_CRITICAL") {
        Some(bit) => Err(bit),
        None => Ok(crate::switch::on("MUD_LANE_CRITICAL")),
    }) {
        Ok(on) => *on,
        Err(bit) => crate::ab::on(*bit),
    }
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn QueryThreadCycleTime(thread: *mut std::ffi::c_void, cycles: *mut u64) -> i32;
}

/// The processor cycles the calling thread ran for so far.
fn thread_cycles() -> u64 {
    let mut cycles = 0;
    // SAFETY: the calling thread's own pseudo handle; a number to write.
    unsafe { QueryThreadCycleTime(windows_sys::Win32::System::Threading::GetCurrentThread(), &mut cycles) };
    cycles
}

/// The time stamp counter's cycles a microsecond, which [`thread_cycles`]
/// counts in, as measured since the first call (`None` before a
/// millisecond has gone by).
fn cycles_per_us() -> Option<f64> {
    static FIRST: OnceLock<(std::time::Instant, u64)> = OnceLock::new();
    // SAFETY: reads the processor's time stamp counter.
    let now = || unsafe { std::arch::x86_64::_rdtsc() };
    let (at, first) = *FIRST.get_or_init(|| (std::time::Instant::now(), now()));
    let us = at.elapsed().as_secs_f64() * 1e6;
    (us >= 1000.0).then(|| now().saturating_sub(first) as f64 / us)
}

/// `GetThreadPriority`'s failure.
const PRIORITY_ERROR: i32 = 0x7fff_ffff;

/// Raises the calling thread to "time critical": the priority it had, where
/// that changed it.
fn raise_critical() -> Option<i32> {
    use windows_sys::Win32::System::Threading::{
        GetCurrentThread, GetThreadPriority, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL,
    };
    // SAFETY: the calling thread's own pseudo handle.
    unsafe {
        let was = GetThreadPriority(GetCurrentThread());
        if was == PRIORITY_ERROR || was >= THREAD_PRIORITY_TIME_CRITICAL {
            return None;
        }
        (SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL) != 0).then_some(was)
    }
}

/// Gives the calling thread back priority `was` ([`raise_critical`]).
fn restore(was: i32) {
    use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority};
    // SAFETY: as in `raise_critical`.
    unsafe { SetThreadPriority(GetCurrentThread(), was) };
}

/// Our thread's work on one entry, from its beginning ([`Go::begin`]) to
/// its end ([`Go::end`]).
pub(super) struct Go {
    kind: Kind,
    cycles: u64,
    prepared: u64,
    slow: bool,
    was: Option<i32>,
}

impl Go {
    pub(super) fn begin(kind: Kind) -> Go {
        // (`MUD_LANE_CORE` under `MUD_AB`: its core given or taken back as
        // the phase changes, once a frame.)
        if kind == Kind::Present {
            crate::cores::follow_lane_core();
        }
        let was = if lane_critical() { raise_critical() } else { None };
        // (`MUD_LINE_WAITS`: where it is while off the processor.)
        crate::linewaits::work_begins();
        Go {
            kind,
            cycles: thread_cycles(),
            prepared: crate::host::frame_clocks().0,
            slow: crate::cores::on_slow_core(),
            was,
        }
    }

    /// The work took `wall_us` microseconds.
    pub(super) fn end(self, wall_us: u64) {
        crate::linewaits::work_ends();
        let go = &GO[self.kind as usize];
        go[WALL].fetch_add(wall_us, Relaxed);
        go[CYCLES].fetch_add(thread_cycles().saturating_sub(self.cycles), Relaxed);
        go[PREPARED].fetch_add(crate::host::frame_clocks().0.saturating_sub(self.prepared), Relaxed);
        if self.slow {
            go[SLOW].fetch_add(wall_us, Relaxed);
        }
        if let Some(was) = self.was {
            restore(was);
        }
    }
}

/// The sums of one [`Kind`] over a stretch: microseconds, cycles, the
/// submitting clock's microseconds, microseconds begun on a slow core.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
struct Sums {
    wall_us: f64,
    cycles: f64,
    prepared_us: f64,
    slow_us: f64,
}

/// The words of the line ([`text`]) for `sums` by [`Kind`] over `frames`
/// frames, at `rate` cycles a microsecond (none: the running shares left
/// out).
fn words(sums: &[Sums; 3], frames: f64, rate: Option<f64>, critical: bool) -> String {
    let ms = |us: f64| us / 1000.0 / frames.max(1e-9);
    let share = |part: f64, of: f64| if of > 0.0 { 100.0 * part / of } else { 0.0 };
    let all = Sums {
        wall_us: sums.iter().map(|s| s.wall_us).sum(),
        cycles: sums.iter().map(|s| s.cycles).sum(),
        prepared_us: sums.iter().map(|s| s.prepared_us).sum(),
        slow_us: sums.iter().map(|s| s.slow_us).sum(),
    };
    let [sub, present, other] = sums;
    let running = match rate.filter(|r| *r > 0.0) {
        Some(rate) => format!(
            "; running on the processor {:.0}% of it (submissions {:.0}%, presents {:.0}%), the rest waiting or put aside by \
             the system",
            share(all.cycles / rate, all.wall_us),
            share(sub.cycles / rate, sub.wall_us),
            share(present.cycles / rate, present.wall_us),
        ),
        None => String::new(),
    };
    format!(
        "the line's thread's work per frame: {:.1} ms, submissions {:.1} (of them preparing by the submitting clock {:.1}, \
         the rest {:.1}), presents {:.1}, signals and waits met {:.1}{running}; begun on a slow core {:.0}%; at \"time \
         critical\" while it works (MUD_LANE_CRITICAL) {}",
        ms(all.wall_us),
        ms(sub.wall_us),
        ms(sub.prepared_us),
        ms((sub.wall_us - sub.prepared_us).max(0.0)),
        ms(present.wall_us),
        ms(other.wall_us),
        share(all.slow_us, all.wall_us),
        if critical { "on" } else { "off" },
    )
}

/// For the frame-rate line: the sums since the last, over `frames` frames,
/// as words (emptied); `None` where our thread did no work.
pub(super) fn text(frames: f64) -> Option<String> {
    let sums: [Sums; 3] = std::array::from_fn(|k| {
        let go = &GO[k];
        Sums {
            wall_us: go[WALL].swap(0, Relaxed) as f64,
            cycles: go[CYCLES].swap(0, Relaxed) as f64,
            prepared_us: go[PREPARED].swap(0, Relaxed) as f64,
            slow_us: go[SLOW].swap(0, Relaxed) as f64,
        }
    });
    let waits = crate::linewaits::words(frames).unwrap_or_default();
    (frames > 0.0 && sums.iter().any(|s| s.wall_us > 0.0))
        .then(|| words(&sums, frames, cycles_per_us(), lane_critical()) + &waits)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_split_the_work_by_kind_and_running_share() {
        // Two frames: submissions 30 ms (24 preparing, 21 running), presents
        // 2 ms (1 running), signals 0.4 ms; 3 ms begun on a slow core; the
        // clock at 1,000 cycles a microsecond.
        let rate = 1000.0;
        let sums = [
            Sums { wall_us: 30_000.0, cycles: 21_000.0 * rate, prepared_us: 24_000.0, slow_us: 3_000.0 },
            Sums { wall_us: 2_000.0, cycles: 1_000.0 * rate, prepared_us: 0.0, slow_us: 0.0 },
            Sums { wall_us: 400.0, cycles: 400.0 * rate, prepared_us: 0.0, slow_us: 0.0 },
        ];
        let text = words(&sums, 2.0, Some(rate), true);
        assert!(text.contains("per frame: 16.2 ms, submissions 15.0 (of them preparing by the submitting clock 12.0, the rest 3.0), presents 1.0, signals and waits met 0.2"), "{text}");
        // 22.4 of 32.4 ms ran: 69 %; submissions 70 %, presents 50 %.
        assert!(text.contains("running on the processor 69% of it (submissions 70%, presents 50%)"), "{text}");
        assert!(text.contains("begun on a slow core 9%"), "{text}");
        assert!(text.ends_with("(MUD_LANE_CRITICAL) on"), "{text}");
        // Without a rate the running shares are left out.
        let text = words(&sums, 2.0, None, false);
        assert!(!text.contains("running on the processor"), "{text}");
        assert!(text.ends_with("(MUD_LANE_CRITICAL) off"), "{text}");
    }

    #[test]
    fn a_prepared_clock_ahead_of_the_wall_leaves_no_negative_rest() {
        let sums = [
            Sums { wall_us: 1_000.0, cycles: 0.0, prepared_us: 1_200.0, slow_us: 0.0 },
            Sums::default(),
            Sums::default(),
        ];
        let text = words(&sums, 1.0, None, false);
        assert!(text.contains("the rest 0.0)"), "{text}");
    }

    #[test]
    fn raising_to_time_critical_and_back() {
        use windows_sys::Win32::System::Threading::{GetCurrentThread, GetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL};
        // SAFETY: the test thread's own pseudo handle.
        let before = unsafe { GetThreadPriority(GetCurrentThread()) };
        let was = raise_critical();
        // SAFETY: as above.
        let during = unsafe { GetThreadPriority(GetCurrentThread()) };
        assert_eq!(during, THREAD_PRIORITY_TIME_CRITICAL);
        assert_eq!(was, Some(before));
        // Already there: nothing to give back.
        assert_eq!(raise_critical(), None);
        restore(before);
        // SAFETY: as above.
        assert_eq!(unsafe { GetThreadPriority(GetCurrentThread()) }, before);
    }

    #[test]
    fn work_counts_go_to_its_kind() {
        // (The sums are process-wide; this test alone adds Other work.)
        let go = Go { kind: Kind::Other, cycles: thread_cycles(), prepared: crate::host::frame_clocks().0, slow: true, was: None };
        let before = GO[Kind::Other as usize][WALL].load(Relaxed);
        go.end(250);
        assert!(GO[Kind::Other as usize][WALL].load(Relaxed) >= before + 250);
        assert!(GO[Kind::Other as usize][SLOW].load(Relaxed) >= 250);
    }
}
