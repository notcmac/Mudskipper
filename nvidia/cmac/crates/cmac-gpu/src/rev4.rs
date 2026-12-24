//! Local NVIDIA experiments, 2026-12-15. Split work earlier only if the GPU
//! is running out of submitted work while the CPU is preparing it. The
//! standard dependency checks remain the only authority for a legal split.
//! The policy never blocks a worker, waits for a timestamp or exceeds the existing group cap.
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

pub(crate) fn adaptive() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| crate::rev3::enabled("CMAC_ADAPTIVE_SUBMIT"))
}

// 2026-12-15: isolate the split controller from translation order for Rev 5.
fn tune_split() -> bool {
    adaptive() || crate::rev5::split()
}

pub(crate) fn wake_early() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| crate::rev3::enabled("CMAC_THIN_EARLY_WAKE"))
}

pub(crate) fn scoped_rt() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        crate::rev3::enabled("CMAC_RT_SCOPED")
            || amd_scoped_rt(cmac_core::switch::on("CMAC_AMD_RT_SCOPED"), crate::barriers::held::track())
    })
}

/// `CMAC_AMD_RT_SCOPED` (lane idle2-rtbar 2026-12-23, R2 of the idle-2 plan): `CMAC_RT_SCOPED` on
/// AMD cards alone, off unless `1` (`asked`) and on an AMD card (`amd`). Its worth is the barrier
/// between a bottom level and a top level built in one call (`crate::rt` `record_jobs`, the
/// level change), not speed (~0.01 ms). Becomes the AMD default if the black box's `rt_join`
/// shows calls that mix levels and a standing run with it shows the same pictures; removed if no
/// call mixes levels.
fn amd_scoped_rt(asked: bool, amd: bool) -> bool {
    let on = asked && amd;
    if on {
        tracing::info!("host ray tracing: a structure build call orders a level change and narrows its instance waits (CMAC_AMD_RT_SCOPED)");
    }
    on
}

// 2026-12-15: publish one consistent decision for each call. Normal is
// the existing policy, including all manually selected grouping limits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
enum Mode {
    #[default]
    Normal,
    Earlier,
    Fewer,
}

#[derive(Default)]
struct Controller {
    current: Mode,
    candidate: Mode,
    repeats: u8,
    hold: u8,
}

struct Sample {
    frame_ms: f64,
    draws: f64,
    behind_ms: f64,
    idle_ms: f64,
    submission_ms: f64,
    spikes: u64,
    frames: f64,
}

impl Controller {
    fn update(&mut self, p: Sample) -> Mode {
        // Ignore menus, loading screens, long pauses and missing clock data.
        if !(4.0..=80.0).contains(&p.frame_ms)
            || p.draws < 500.0
            || p.frames < 10.0
            || !(0.0..=p.frame_ms).contains(&p.idle_ms)
            || !(0.0..=p.idle_ms).contains(&p.behind_ms)
        {
            *self = Self::default();
            return self.current;
        }
        let target = if p.spikes >= 2 || p.submission_ms >= p.frame_ms * 0.30 {
            // Keep the existing granularity if the card is also starving.
            if p.behind_ms > 0.5 {
                Mode::Normal
            } else {
                Mode::Fewer
            }
        } else if p.behind_ms > 0.35 && p.behind_ms > p.frame_ms * 0.02 {
            Mode::Earlier
        } else if p.idle_ms < p.frame_ms * 0.015 && p.submission_ms > 0.35 {
            Mode::Fewer
        } else {
            Mode::Normal
        };
        if self.hold > 0 {
            self.hold -= 1;
            return self.current;
        }
        if target != self.candidate {
            self.candidate = target;
            self.repeats = 0;
        }
        self.repeats = self.repeats.saturating_add(1);
        if self.current != target && self.repeats >= 2 {
            self.current = target;
            self.hold = 2;
            self.repeats = 0;
        }
        self.current
    }
}

static MODE: AtomicU8 = AtomicU8::new(0);
static SUBMIT_US: AtomicU64 = AtomicU64::new(0);
static SPIKES: AtomicU64 = AtomicU64::new(0);

pub(crate) fn submission(us: u64) {
    if tune_split() || crate::rev3::timing() {
        SUBMIT_US.fetch_add(us, Relaxed);
    }
}

pub(crate) fn frame(us: u64) {
    if (tune_split() || crate::rev3::timing()) && us >= 50_000 {
        SPIKES.fetch_add(1, Relaxed);
    }
}

fn limits(mode: u8, weight: u64, parts: usize) -> (u64, usize) {
    if mode == Mode::Earlier as u8 {
        // At most the existing three groups. Respect the lower thread count
        // policy and halve the threshold just once, never recursively.
        (weight.div_ceil(2), parts)
    } else if mode == Mode::Fewer as u8 {
        (weight.saturating_mul(2), parts.min(2))
    } else {
        (weight, parts)
    }
}

pub(crate) fn split(weight: u64, parts: usize) -> (u64, usize) {
    static PINNED: OnceLock<bool> = OnceLock::new();
    if !tune_split()
        || *PINNED.get_or_init(|| {
            std::env::var_os("CMAC_SEND_AS_PREPARED_MIN_WEIGHT").is_some()
                || std::env::var_os("CMAC_SEND_AS_PREPARED_PARTS").is_some()
        })
    {
        return (weight, parts);
    }
    limits(MODE.load(Relaxed), weight, parts)
}

// 2026-12-15: these are host queue counts, not a claim that compute and
// graphics execute at the same time. The existing card clock measures overlap.
static LISTS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
static RT: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];
pub(crate) fn queued(queue: usize, lists: usize) {
    if crate::rev3::timing()
        && let Some(n) = LISTS.get(queue)
    {
        n.fetch_add(lists as u64, Relaxed);
    }
}

pub(crate) fn builds(
    count: usize,
    barriers: usize,
    scoped: usize,
    scratch_only: usize,
    concurrent: usize,
) {
    if crate::rev3::timing() {
        for (sum, n) in RT
            .iter()
            .zip([count, barriers, scoped, scratch_only, concurrent])
        {
            sum.fetch_add(n as u64, Relaxed);
        }
    }
}

/// 2026-12-15: sample once per meter second, outside the queue lock.
/// Missing measurements reset to stock. No limit changes in a diagnostic control.
pub(crate) fn second(frames: f64, ms: f64, draws: f64, clocks: Option<[f64; 6]>) {
    if !tune_split() && !crate::rev3::timing() {
        return;
    }
    let [idle, behind, waiting, both, graphics, compute] = clocks.unwrap_or([-1.0; 6]);
    let submit = SUBMIT_US.swap(0, Relaxed) as f64 / (1000.0 * frames.max(1.0));
    let spikes = SPIKES.swap(0, Relaxed);
    if tune_split() {
        static CONTROL: OnceLock<Mutex<Controller>> = OnceLock::new();
        let mode = CONTROL
            .get_or_init(Mutex::default)
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .update(Sample {
                frames,
                frame_ms: ms,
                draws,
                // 2026-12-15: clock rounding reached 0.06 us. Only the new split
                // trial tolerates a sub-microsecond overshoot. Preserve real outliers.
                behind_ms: rounded_behind(behind, idle, crate::rev5::split()),
                idle_ms: idle,
                submission_ms: submit,
                spikes,
            });
        if MODE.swap(mode as u8, Relaxed) != mode as u8 {
            tracing::info!(
                ?mode,
                idle,
                behind,
                submit,
                spikes,
                "NVIDIA adaptive submission change"
            );
        }
    }
    if crate::rev3::timing() {
        let [direct_lists, compute_lists] = LISTS.each_ref().map(|n| n.swap(0, Relaxed));
        let [
            builds,
            inter_build_barriers,
            scoped_barriers,
            scratch_only,
            skipped_array_waits,
        ] = RT.each_ref().map(|n| n.swap(0, Relaxed));
        tracing::info!(
            frames,
            direct_lists,
            compute_lists,
            // 2026-12-15: retain the control input and decision for the paired trace.
            submit,
            spikes,
            mode = MODE.load(Relaxed),
            idle,
            behind,
            waiting,
            both,
            graphics,
            compute,
            builds,
            inter_build_barriers,
            scoped_barriers,
            scratch_only,
            skipped_array_waits,
            "NVIDIA queue and ray tracing sample (clock ms per frame, -1 if unavailable)"
        );
    }
}

fn rounded_behind(behind: f64, idle: f64, enable: bool) -> f64 {
    if enable && idle >= 0.0 && behind > idle && behind - idle <= 0.0001 {
        idle
    } else {
        behind
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_amd_scoped_switch_is_off_unless_asked_and_on_amd() {
        assert!(!amd_scoped_rt(false, true));
        assert!(!amd_scoped_rt(true, false));
        assert!(amd_scoped_rt(true, true));
    }
    #[test]
    fn rounding_is_opt_in_and_does_not_hide_impossible_values() {
        assert_eq!(rounded_behind(0.10006, 0.1, true), 0.1);
        assert_eq!(rounded_behind(0.10006, 0.1, false), 0.10006);
        assert_eq!(rounded_behind(0.12, 0.1, true), 0.12);
    }

    fn sample(idle: f64, behind: f64) -> Sample {
        Sample {
            frame_ms: 20.0,
            draws: 8000.0,
            frames: 50.0,
            idle_ms: idle,
            behind_ms: behind,
            submission_ms: 1.0,
            spikes: 0,
        }
    }

    #[test]
    fn stable_samples_and_cooldown_prevent_flapping() {
        let mut c = Controller::default();
        assert_eq!(c.update(sample(2.0, 1.1)), Mode::Normal);
        assert_eq!(c.update(sample(2.0, 1.1)), Mode::Earlier);
        for _ in 0..3 {
            assert_eq!(c.update(sample(0.1, 0.1)), Mode::Earlier);
        }
        assert_eq!(c.update(sample(0.1, 0.1)), Mode::Fewer);
        assert_eq!(c.update(sample(-1.0, -1.0)), Mode::Normal);
    }

    #[test]
    fn never_chase_title_idle_or_menus() {
        let mut c = Controller::default();
        for _ in 0..12 {
            assert_eq!(c.update(sample(6.0, 0.0)), Mode::Normal);
            assert_eq!(
                c.update(Sample {
                    draws: 1.0,
                    ..sample(2.0, 1.8)
                }),
                Mode::Normal
            );
            assert_eq!(
                c.update(Sample {
                    spikes: 3,
                    ..sample(2.0, 1.8)
                }),
                Mode::Normal
            );
        }
    }

    #[test]
    fn group_limit_is_bounded_even_for_unusual_inputs() {
        for weight in [0, 1, 256, 512, u64::MAX] {
            for parts in [2, 3] {
                assert_eq!(limits(0, weight, parts), (weight, parts));
                assert_eq!(limits(1, weight, parts), (weight.div_ceil(2), parts));
                assert_eq!(limits(2, weight, parts), (weight.saturating_mul(2), 2));
            }
        }
    }
}
