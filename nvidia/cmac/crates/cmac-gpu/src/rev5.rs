//! 2026-12-15: isolate local NVIDIA experiments. One immutable process setting,
//! no profile writes, no driver overrides, no worker or queue count changes.
//! The diagnostic ID names a host present interval, never a simulation tick.
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

macro_rules! options {
    ($($feature:ident),+) => {
        #[derive(Default)]
        struct Trial { $($feature: bool,)+ }
        impl Trial {
            fn parse(value: &str) -> Self {
                let mut t = Self::default();
                for word in value.split(',').map(str::trim) {
                    match word {
                        $(stringify!($feature) => t.$feature = true,)+
                        "" | "off" => (),
                        // Reject a mistyped bundle instead of scoring a partial run.
                        _ => return Self::default(),
                    }
                }
                t
            }
            fn enabled(&self) -> bool { $(self.$feature)||+ }
        }
        $(
            #[inline]
            pub(crate) fn $feature() -> bool { trial().$feature }
        )+
    };
}
// 2026-12-15: extend the same all-or-nothing parser for Rev 6. The
// existing option 24 bundle and ordinary launches enable none of these.
options!(
    trace, predict, priority, order, split, guard, stream, pso, packets, index, bindings, sample,
    markers, sweep, chain, ranges, samplers, recording, states, warmup, streaming, upload, gaps,
    sizes, boundaries, slmarkers, pad, driver
);

fn trial() -> &'static Trial {
    static TRIAL: OnceLock<Trial> = OnceLock::new();
    TRIAL.get_or_init(|| Trial::parse(&std::env::var("CMAC_REV5").unwrap_or_default()))
}

static FRAME: AtomicU64 = AtomicU64::new(1);

pub(crate) fn frame() -> u64 {
    FRAME.load(Relaxed)
}

// 2026-12-15: short lead-up for spikes smaller than 33 ms on fast cards.
// Compare against earlier samples, never against a window including this spike.
#[derive(Default)]
struct Intervals {
    ring: [u64; 15],
    next: usize,
    filled: usize,
}

impl Intervals {
    fn record(&mut self, us: u64) -> bool {
        if us == 0 || us > 1_000_000 {
            *self = Self::default();
            return us > 0;
        }
        let jump = if self.filled >= 7 {
            let mut recent = self.ring;
            let (_, median, _) = recent[..self.filled].select_nth_unstable(self.filled / 2);
            us >= *median + 4_000 && us * 2 >= *median * 3
        } else {
            false
        };
        self.ring[self.next] = us;
        self.next = (self.next + 1) % self.ring.len();
        self.filled = (self.filled + 1).min(self.ring.len());
        us >= 33_334 || jump
    }
}

// 2026-12-15: correlate the driver's token with CPU timestamps only. A
// frame can overlap the next simulation. Drop contended samples. No sums
// across stages, waits, or assumption that the last marker is scan-out.
#[derive(Clone, Copy, Default)]
struct Timeline {
    id: u64,
    at: [u64; 8],
}

static TIMINGS: Mutex<[Timeline; 64]> = Mutex::new([Timeline { id: 0, at: [0; 8] }; 64]);

pub(crate) fn phase(id: u64, step: usize) {
    if !markers() || id == 0 {
        return;
    }
    let Ok(mut times) = TIMINGS.try_lock() else {
        return;
    };
    let t = &mut times[id as usize % 64];
    if t.id != id {
        if t.id > id {
            return;
        }
        *t = Timeline {
            id,
            ..Default::default()
        };
    }
    t.at[step] = crate::rev3::micros();
}

fn report_latency(capture: bool) {
    if !markers() || !(capture || frame().is_multiple_of(60)) {
        return;
    }
    let Some(t) = TIMINGS.try_lock().ok().and_then(|times| {
        times
            .iter()
            .filter(|t| t.at[5] != 0)
            .max_by_key(|t| t.at[5])
            .copied()
    }) else {
        return;
    };
    let [tick, end, submit, composed, begin, presented, built, posted] = t.at;
    tracing::info!(
        frame = frame(),
        token = t.id,
        tick,
        end,
        built,
        posted,
        submit,
        composed,
        begin,
        presented,
        "rev5 latest completed CPU markers in us, zero missing"
    );
}

// 2026-12-15: count actual merged entries, without claiming GPU savings.
static BEFORE: AtomicU64 = AtomicU64::new(0);
static JOINED: AtomicU64 = AtomicU64::new(0);
pub(crate) fn barriers(before: usize, after: usize) {
    if trace() {
        BEFORE.fetch_add(before as u64, Relaxed);
        JOINED.fetch_add((before - after) as u64, Relaxed);
    }
}

pub(crate) fn present(us: u64) {
    if !trial().enabled() {
        return;
    }
    if trace() || predict() {
        static INTERVALS: Mutex<Intervals> = Mutex::new(Intervals {
            ring: [0; 15],
            next: 0,
            filled: 0,
        });
        let capture = INTERVALS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .record(us);
        crate::list::finishers(frame(), us, capture);
        report_latency(capture);
    }
    if trace() {
        // 2026-12-15: keep RT cache counters out of scored trials.
        if sizes() && frame().is_multiple_of(300) {
            crate::rt::report_trial_sizes();
        }
        // 2026-12-15: diagnose slow submissions without sampling scored drives.
        if frame().is_multiple_of(300) {
            crate::draw::report_cpu();
        }
        if ranges() && frame().is_multiple_of(300) {
            tracing::info!(
                eligible = BEFORE.swap(0, Relaxed),
                joined = JOINED.swap(0, Relaxed),
                "rev5 texture barrier entries"
            );
        }
        crate::descriptor::inspect_standing(frame());
        crate::detile_gpu::present(us);
        crate::pipeline::report_first_use(us);
    }
    // 2026-12-15: retain the active selection in the play log for matching runs.
    if FRAME.fetch_add(1, Relaxed) == 1 {
        tracing::info!(options = %std::env::var("CMAC_REV5").unwrap_or_default(), "rev5 first present");
        crate::rev7::started();
        // 2026-12-15. Record engine acceptance separately from the launch request.
        crate::rev8::started();
        // 2026-12-16. Distinguish the new renderer from its launcher request.
        crate::rev9::started();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn trial_is_explicit_and_partial_names_fail_closed() {
        for s in ["", "off", "stream,unknown", "1", "priority,pri"] {
            assert!(!Trial::parse(s).enabled());
        }
        let on = Trial::parse("priority, stream, pso,packets,index");
        assert!(on.priority && on.stream && on.pso && on.packets && on.index);
        assert!(!on.order && !on.split && !on.trace && !on.sample && !on.markers);
    }
    // 2026-12-15: real trial spelling is the contract with the launcher.
    #[test]
    fn sixth_trial_keeps_reference_scheduling_without_profilers() {
        let t = Trial::parse(
            "guard,pso,stream,index,bindings,packets,ranges,sweep,chain,samplers,recording,states,warmup,streaming,gaps,sizes,boundaries,pad",
        );
        assert!(t.guard && t.stream && t.pso && t.chain && t.bindings && t.index);
        assert!(t.recording && t.samplers && t.states && t.warmup && t.streaming);
        assert!(t.gaps && t.sizes && t.boundaries && t.pad);
        assert!(!t.priority && !t.upload && !t.slmarkers && !t.trace && !t.markers);
        assert!(!Trial::parse("pad,states,boundariess").enabled());
    }

    #[test]
    fn capture_absolute_and_relative_hitches_without_carrying_a_pause() {
        let mut r = Intervals::default();
        for _ in 0..24 {
            assert!(!r.record(12_000));
        }
        assert!(!r.record(17_999));
        assert!(r.record(18_000));
        assert!(r.record(1_100_000));
        assert!(!r.record(19_000));
        assert!(r.record(33_334));
    }
}
