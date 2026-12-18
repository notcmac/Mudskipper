//! Rev 5, 2026-12-15. An observed half-second hitch had 64 successful blob
//! loads and no compiles. Match each creator and waiter by full pipeline key.
//! Times on different threads overlap. Only the diagnostic presenter logs,
//! with two bounded buffers and no waiting for a worker or a log consumer.
use super::PipelineKey;
use std::cell::Cell;
use std::fmt::Write;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

/// One first demand, successful driver call, or blocking interval. No draw hits.
#[derive(Clone, Copy)]
enum Kind {
    Asked {
        hinted: bool,
        ready: bool,
    },
    Made {
        cached: bool,
        worker: u32,
        retained: bool,
    },
    Blocked {
        inline: bool,
    },
}

/// Use the same present number as the command recording timeline.
#[derive(Clone, Copy)]
struct Event {
    key: PipelineKey,
    frame: u64,
    us: u64,
    kind: Kind,
}

/// Room for the observed burst, its first asks and several waiters per object.
const CAP: usize = 512;
static EVENTS: LazyLock<Mutex<Vec<Event>>> = LazyLock::new(|| Mutex::new(Vec::with_capacity(CAP)));
static REPORT: LazyLock<Mutex<Vec<Event>>> = LazyLock::new(|| Mutex::new(Vec::with_capacity(CAP)));
static LOST: AtomicU64 = AtomicU64::new(0);

/// Never hold up translation for a trace. A contention loss is counted.
fn record(key: PipelineKey, kind: Kind, us: u64) {
    let frame = crate::rev5::frame();
    if let Ok(mut events) = EVENTS.try_lock()
        && events.len() < CAP
    {
        events.push(Event {
            key,
            frame,
            us,
            kind,
        });
    } else {
        LOST.fetch_add(1, Relaxed);
    }
}

thread_local! {
    /// The actual driver call is below cache lookup and has only a blob name.
    /// Join it to its owning creation on the same thread, without a shared map.
    static DRIVER: Cell<Option<(bool, Duration)>> = const { Cell::new(None) };
}

/// Begin an independent creation even if the last one unwound.
pub(super) fn clear_driver() {
    DRIVER.set(None);
}

/// Save the cost of the successful driver attempt only.
pub(super) fn driver(cached: bool, duration: Duration) {
    DRIVER.set(Some((cached, duration)));
}

// 2026-12-17. Count every successful driver call after the loading barrier,
// including worker compiles that never blocked a draw. Log fresh keys only.
// Pending::make has already merged reusable entries into the warm manifest.
static WORLD_FRESH: AtomicU64 = AtomicU64::new(0);
static WORLD_REUSED: AtomicU64 = AtomicU64::new(0);

pub(super) fn report_world() {
    let compiled = WORLD_FRESH.load(Relaxed);
    let reloaded = WORLD_REUSED.load(Relaxed);
    tracing::info!(compiled, reloaded, total = compiled + reloaded, "pipelines: driver creations after loading");
}

/// A manifest skip or an outright failure has no successful cost.
pub(super) fn made(key: PipelineKey, worker: u32, retained: bool) {
    if let Some((cached, duration)) = DRIVER.take() {
        if cached {
            WORLD_REUSED.fetch_add(1, Relaxed);
        } else {
            WORLD_FRESH.fetch_add(1, Relaxed);
            tracing::info!(pipeline = %key, worker, retained, us = duration.as_micros() as u64,
                "pipelines: new driver compile after loading");
        }
        if !crate::rev5::trace() {
            return;
        }
        record(
            key,
            Kind::Made {
                cached,
                worker,
                retained,
            },
            duration.as_micros() as u64,
        );
    }
}

/// A first draw with a hint shows whether the worker won the race.
pub(super) fn asked(key: PipelineKey, hinted: bool, ready: bool) {
    record(key, Kind::Asked { hinted, ready }, 0);
}

/// One actual blocking scope. The list timeline uses the printed key prefix.
pub(super) fn blocked(key: PipelineKey, inline: bool, duration: Duration) {
    let us = duration.as_micros() as u64;
    crate::list::pipeline_wait(u64::from_be_bytes(key.0[..8].try_into().unwrap()), us);
    record(key, Kind::Blocked { inline }, us);
}

/// Keep readiness, driver time and blocked time independent. Summing them
/// would double-count an inline make and concurrent waits for the same key.
#[derive(Default)]
struct Summary {
    ready: u64,
    missing: u64,
    early_ready: u64,
    early_late: u64,
    cached: u64,
    fresh: u64,
    retained: u64,
    cached_us: u64,
    fresh_us: u64,
    inline_us: u64,
    wait_us: u64,
}

impl Summary {
    /// Count observations without treating a warmed disk entry as live.
    fn add(&mut self, e: &Event) {
        match e.kind {
            Kind::Asked { hinted, ready } => {
                self.ready += u64::from(ready);
                self.missing += u64::from(!ready);
                self.early_ready += u64::from(hinted && ready);
                self.early_late += u64::from(hinted && !ready);
            }
            Kind::Made {
                cached, retained, ..
            } => {
                self.retained += u64::from(retained);
                if cached {
                    self.cached += 1;
                    self.cached_us += e.us;
                } else {
                    self.fresh += 1;
                    self.fresh_us += e.us;
                }
            }
            Kind::Blocked { inline: true } => self.inline_us += e.us,
            Kind::Blocked { inline: false } => self.wait_us += e.us,
        }
    }
}

/// Report a sparse batch only at a present. A delayed handoff retains each
/// event's original frame ID. Uncontended ordinary hits need no log output.
pub(crate) fn report_first_use(interval_us: u64) {
    let Ok(mut batch) = REPORT.try_lock() else {
        return;
    };
    let Ok(mut incoming) = EVENTS.try_lock() else {
        return;
    };
    batch.clear();
    std::mem::swap(&mut *batch, &mut *incoming);
    drop(incoming);
    let lost = LOST.swap(0, Relaxed);
    if batch.is_empty() && lost == 0 {
        return;
    }
    let mut s = Summary::default();
    for event in batch.iter() {
        s.add(event);
    }
    // Keep the already-live keys on a hitch so a repeat can show a warm
    // first use. Suppress ordinary first hits on short intervals.
    if interval_us < 33_334 {
        batch.retain(|e| {
            !matches!(
                e.kind,
                Kind::Asked {
                    hinted: false,
                    ready: true
                }
            )
        });
    }
    if batch.is_empty() && lost == 0 {
        return;
    }
    let frame = crate::rev5::frame();
    tracing::info!(
        frame,
        interval_us,
        lost,
        first_ready = s.ready,
        first_missing = s.missing,
        early_ready = s.early_ready,
        early_late = s.early_late,
        cached = s.cached,
        fresh = s.fresh,
        retained = s.retained,
        cached_us = s.cached_us,
        fresh_us = s.fresh_us,
        inline_us = s.inline_us,
        wait_us = s.wait_us,
        "rev5: live pipeline demand"
    );
    // Include all related keys for a burst. Limit ordinary-frame details to
    // significant waits. A positive worker number is the index plus one.
    if interval_us < 33_334 && s.wait_us + s.inline_us < 2_000 && s.cached + s.fresh < 8 {
        return;
    }
    for chunk in batch.chunks(16) {
        let mut rows = String::new();
        for e in chunk {
            let _ = write!(rows, "{}:{}:", e.frame, e.key);
            match e.kind {
                Kind::Asked { hinted, ready } => {
                    let _ = write!(rows, "ask:{hinted}:{ready} ");
                }
                Kind::Made {
                    cached,
                    worker,
                    retained,
                } => {
                    let source = if cached { "cached" } else { "fresh" };
                    let _ = write!(rows, "{source}:{}:{worker}:{retained} ", e.us);
                }
                Kind::Blocked { inline } => {
                    let source = if inline { "inline" } else { "wait" };
                    let _ = write!(rows, "{source}:{} ", e.us);
                }
            }
        }
        tracing::info!(frame, rows = %rows, "rev5: pipeline keys");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-12-15. Waiting twice does not imply creating two pipelines.
    #[test]
    fn separate_driver_cost_from_overlapping_waiters_and_hints() {
        let mut s = Summary::default();
        let mut add = |kind, us| {
            s.add(&Event {
                key: PipelineKey([1; 16]),
                frame: 17,
                us,
                kind,
            })
        };
        add(
            Kind::Asked {
                hinted: true,
                ready: false,
            },
            0,
        );
        add(
            Kind::Made {
                cached: true,
                retained: true,
                worker: 1,
            },
            19_000,
        );
        add(Kind::Blocked { inline: false }, 11_000);
        add(Kind::Blocked { inline: false }, 7_000);
        add(
            Kind::Made {
                cached: false,
                retained: false,
                worker: 0,
            },
            3_000,
        );
        add(Kind::Blocked { inline: true }, 4_000);
        assert_eq!((s.missing, s.early_late, s.early_ready), (1, 1, 0));
        assert_eq!((s.cached, s.fresh, s.retained), (1, 1, 1));
        assert_eq!((s.cached_us, s.fresh_us), (19_000, 3_000));
        assert_eq!((s.wait_us, s.inline_us), (18_000, 4_000));
    }

    /// 2026-12-15. A panic or skip cannot lend its cached result to the next job.
    #[test]
    fn reset_discards_the_last_driver_measurement() {
        driver(true, Duration::from_secs(2));
        clear_driver();
        assert_eq!(DRIVER.take(), None);
        driver(false, Duration::from_micros(713));
        assert_eq!(DRIVER.take(), Some((false, Duration::from_micros(713))));
        assert_eq!(DRIVER.take(), None);
    }
}
