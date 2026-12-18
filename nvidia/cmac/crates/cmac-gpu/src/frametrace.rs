//! `CMAC_FRAME_TRACE=<file>`, a measurement only: a line per present, for
//! how evenly frames come and what the submitting thread waited for in each.
//!
//! Nothing is traced, and nothing else changes, unless the variable names a
//! file. With it, each present adds a line to a buffer in memory (no system
//! call); every [`ROWS`] lines the buffer is handed to a thread of the
//! trace's own, which appends it to the file. The lines still in the buffer
//! when the process ends are lost (at most [`ROWS`] presents: run a few
//! seconds longer than the stretch that is wanted).
//!
//! The file is comma-separated, a header first. Two kinds of line:
//!
//! `P`: a present, written on the thread that presents, just after the swap
//! chain's `Present` returned. Its columns: the frame's number from the
//! trace's start; `t_us`, microseconds from the trace's start at which
//! `Present` returned; `dt_us` from the present before; then the hitch
//! line's sums since the present before, in microseconds, as they are there
//! (`crate::host::hitch_line`; they overlap across threads and are all 0
//! with `CMAC_HITCH_MS=0`): `present_us` (this frame's `Present` call),
//! `dlssfg_us`, `prep_us` (preparing submissions), `pre_prep_us` (waiting
//! for the submission lock), `gpu_wait_us` (the submitting threads' waits for
//! the card), `thin_wait_us`, `reflex_us`, `frame_wait_us`, `heapfeed_us`,
//! `pso_wait_us`; `draws` in the frame; `subs_flying`, host submissions
//! started and not landed at that moment; `presents_flying`, earlier
//! presents the card had not finished when this one was sent; `flown`, the
//! host submission this present's copy went as (0: not sent ahead); then the
//! frame's preparing by stage (`crate::prep_timeline::FRAME_COLUMNS`: the ten
//! stages of a submission's preparing summed over the frame's submissions,
//! wall time with the settling of flights inside; how many submissions and
//! lists; the settling; the copies of title memory, time and bytes; the
//! longest one submission's preparing).
//!
//! `T`: the title's update thread began a game tick (`crate::reflex`, after
//! the driver's sleep where Reflex is on): `t_us`. The title steps its world
//! by its own time from tick to tick.
//!
//! `L`: a present's submission landed (the card had finished the frame and
//! its copy to the back buffer), written on the thread that lands
//! submissions when it saw the fence: `flown` as in the `P` line it belongs
//! to, and `t_us`. The time is when that thread saw it, which follows the
//! card's own finish by its wake-up. Only with presents sent ahead.

use std::fmt::Write as _;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

/// The lines kept in memory before they go to the file.
const ROWS: usize = 256;

struct Trace {
    epoch: std::time::Instant,
    /// The lines not yet handed over, and how many they are.
    buffer: Mutex<(String, usize)>,
    /// To the thread that writes the file.
    to_file: Mutex<std::sync::mpsc::Sender<String>>,
    frames: AtomicU64,
    drawn: AtomicU64,
    /// Told by the present ahead of its line: the submission it flew as and
    /// the earlier presents in the air.
    flown: AtomicU64,
    air: AtomicU64,
}

static TRACE: OnceLock<Option<Trace>> = OnceLock::new();

const HEADER: &str = "kind,frame,t_us,dt_us,present_us,dlssfg_us,prep_us,pre_prep_us,gpu_wait_us,thin_wait_us,reflex_us,\
                      frame_wait_us,heapfeed_us,pso_wait_us,draws,subs_flying,presents_flying,flown,";

fn trace() -> Option<&'static Trace> {
    TRACE
        .get_or_init(|| {
            let path = std::env::var_os("CMAC_FRAME_TRACE").filter(|p| !p.is_empty())?;
            let path = std::path::PathBuf::from(path);
            let mut file = match std::fs::File::create(&path) {
                Ok(file) => file,
                Err(e) => {
                    tracing::warn!("the frame trace (CMAC_FRAME_TRACE): the file could not be made ({e}); no trace");
                    return None;
                }
            };
            let (to_file, lines) = std::sync::mpsc::channel::<String>();
            let made = std::thread::Builder::new().name("cmac-frame-trace".into()).spawn(move || {
                use std::io::Write as _;
                let _ = file.write_all(HEADER.as_bytes());
                let _ = file.write_all(crate::prep_timeline::FRAME_COLUMNS.as_bytes());
                let _ = file.write_all(b"\n");
                for text in lines {
                    let _ = file.write_all(text.as_bytes());
                    let _ = file.flush();
                }
            });
            if let Err(e) = made {
                tracing::warn!("the frame trace (CMAC_FRAME_TRACE): no thread to write the file ({e}); no trace");
                return None;
            }
            tracing::info!(
                "the frame trace (CMAC_FRAME_TRACE): a line per present, written every {ROWS} lines; the last lines before \
                 the process ends are not written"
            );
            Some(Trace {
                epoch: std::time::Instant::now(),
                buffer: Mutex::new((String::with_capacity(ROWS * 160), 0)),
                to_file: Mutex::new(to_file),
                frames: AtomicU64::new(0),
                drawn: AtomicU64::new(0),
                flown: AtomicU64::new(0),
                air: AtomicU64::new(0),
            })
        })
        .as_ref()
}

/// Whether presents are traced (`CMAC_FRAME_TRACE` names a file that could
/// be made; read once).
pub(crate) fn on() -> bool {
    trace().is_some()
}

impl Trace {
    fn us(&self, at: std::time::Instant) -> u64 {
        at.saturating_duration_since(self.epoch).as_micros() as u64
    }

    /// Adds a line; a full buffer goes to the file's thread.
    fn add(&self, line: impl FnOnce(&mut String)) {
        let full = {
            let mut b = self.buffer.lock().unwrap_or_else(|e| e.into_inner());
            line(&mut b.0);
            b.1 += 1;
            if b.1 >= ROWS {
                b.1 = 0;
                Some(std::mem::replace(&mut b.0, String::with_capacity(ROWS * 160)))
            } else {
                None
            }
        };
        if let Some(text) = full {
            let _ = self.to_file.lock().unwrap_or_else(|e| e.into_inner()).send(text);
        }
    }
}

/// The present about to be counted flew as host submission `flown` (0: not
/// sent ahead) with `air` earlier presents not finished.
pub(crate) fn presenting(flown: u64, air: u64) {
    if let Some(t) = trace() {
        t.flown.store(flown, Relaxed);
        t.air.store(air, Relaxed);
    }
}

/// A present returned at `now`, `dt_us` after the one before; `sums`: the
/// hitch line's slots since then, microseconds; `flying`: host submissions
/// started and not landed.
pub(crate) fn present(now: std::time::Instant, dt_us: u64, sums: &[u64; 10], flying: u64) {
    let Some(t) = trace() else { return };
    let frame = t.frames.fetch_add(1, Relaxed);
    let drawn = crate::draw::drawn();
    let draws = drawn.saturating_sub(t.drawn.swap(drawn, Relaxed));
    let (flown, air) = (t.flown.swap(0, Relaxed), t.air.swap(0, Relaxed));
    let at = t.us(now);
    t.add(|s| {
        let _ = write!(s, "P,{frame},{at},{dt_us}");
        for v in sums {
            let _ = write!(s, ",{v}");
        }
        let _ = write!(s, ",{draws},{flying},{air},{flown}");
        for v in crate::prep_timeline::last() {
            let _ = write!(s, ",{v}");
        }
        s.push('\n');
    });
}

/// The present that flew as host submission `flown` landed.
pub(crate) fn landed(flown: u64) {
    let now = std::time::Instant::now();
    if landings_on() {
        let mut l = LANDINGS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(before) = l.0.replace(now) {
            l.1.push(now.saturating_duration_since(before).as_micros().min(u128::from(u32::MAX)) as u32);
        }
    }
    let Some(t) = trace() else { return };
    let at = t.us(now);
    t.add(|s| {
        let _ = writeln!(s, "L,{flown},{at}");
    });
}

/// The last landing of a present, and the times between landings since the
/// last line ([`landings_line`]), microseconds.
static LANDINGS: Mutex<(Option<std::time::Instant>, Vec<u32>)> = Mutex::new((None, Vec::new()));
/// The same of the title's game ticks ([`tick`]).
static TICKS: Mutex<(Option<std::time::Instant>, Vec<u32>)> = Mutex::new((None, Vec::new()));

/// The title's update thread is about to run a game tick (`crate::reflex`,
/// after the driver's sleep where Reflex is on): a `T` line with its time,
/// and the time since the tick before for [`landings_line`]. The title steps
/// its world by its own time from tick to tick, so these are the steps the
/// frames stand for. Nothing without the trace or `CMAC_THIN_HITCH_MS`.
pub(crate) fn tick() {
    // (`CMAC_TICK_HITCH_MS`, a measurement of its own: the tick's time for its watcher. 2026-12-18.)
    crate::thinhitch::ticked();
    if !landings_on() {
        return;
    }
    let now = std::time::Instant::now();
    {
        let mut l = TICKS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(before) = l.0.replace(now) {
            l.1.push(now.saturating_duration_since(before).as_micros().min(u128::from(u32::MAX)) as u32);
        }
    }
    let Some(t) = trace() else { return };
    let at = t.us(now);
    t.add(|s| {
        let _ = writeln!(s, "T,{at}");
    });
}

/// Whether the times between the presents' landings are kept for their line:
/// with the trace or with `CMAC_THIN_HITCH_MS` (measurements; read once).
pub(crate) fn landings_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| on() || crate::thinhitch::on())
}

/// What [`landings_line`] says of `times` (microseconds, at least two): the
/// shortest, median, 95th and 99th percentile and longest in milliseconds,
/// then the median, 95th percentile and largest change from one to the next.
fn spread(mut times: Vec<u32>) -> [f64; 8] {
    let mut steps: Vec<u32> = times.windows(2).map(|w| w[0].abs_diff(w[1])).collect();
    times.sort_unstable();
    steps.sort_unstable();
    let at = |sorted: &[u32], share: f64| f64::from(sorted[((sorted.len() - 1) as f64 * share).round() as usize]) / 1e3;
    [
        at(&times, 0.0),
        at(&times, 0.5),
        at(&times, 0.95),
        at(&times, 0.99),
        at(&times, 1.0),
        at(&steps, 0.5),
        at(&steps, 0.95),
        at(&steps, 1.0),
    ]
}

/// Beside the line of the times between presents (`crate::host`, taken where
/// the present call returned): the same of the presents' landings, the
/// moments the card had finished each frame and its copy to the back buffer,
/// which is what reaches the screen. Seen by the thread that lands
/// submissions, so each follows the card's own finish by that thread's
/// wake-up. Only presents sent ahead land; nothing without the trace or
/// `CMAC_THIN_HITCH_MS`.
pub(crate) fn landings_line() {
    if !landings_on() {
        return;
    }
    let times = std::mem::take(&mut LANDINGS.lock().unwrap_or_else(|e| e.into_inner()).1);
    if times.len() >= 2 {
        let n = times.len();
        let s = spread(times);
        tracing::info!(
            "times between the presents' landings (the card had finished the frame: what reaches the screen) over {n} \
             frames: shortest {:.1} ms, median {:.1}, 95th percentile {:.1}, 99th {:.1}, longest {:.1}; change from one to \
             the next: median {:.1} ms, 95th percentile {:.1}, largest {:.1}",
            s[0],
            s[1],
            s[2],
            s[3],
            s[4],
            s[5],
            s[6],
            s[7]
        );
    }
    let times = std::mem::take(&mut TICKS.lock().unwrap_or_else(|e| e.into_inner()).1);
    if times.len() >= 2 {
        let n = times.len();
        let s = spread(times);
        tracing::info!(
            "times between the title's game ticks (the steps its frames stand for) over {n} ticks: shortest {:.1} ms, median \
             {:.1}, 95th percentile {:.1}, 99th {:.1}, longest {:.1}; change from one to the next: median {:.1} ms, 95th \
             percentile {:.1}, largest {:.1}",
            s[0],
            s[1],
            s[2],
            s[3],
            s[4],
            s[5],
            s[6],
            s[7]
        );
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_spread_of_times_and_of_their_changes() {
        // 16, 20, 18, 30 ms: sorted 16 18 20 30; changes 4, 2, 12, sorted 2 4 12.
        let s = super::spread(vec![16_000, 20_000, 18_000, 30_000]);
        assert_eq!(s[0], 16.0);
        assert_eq!(s[1], 20.0);
        assert_eq!(s[4], 30.0);
        assert_eq!([s[5], s[6], s[7]], [4.0, 12.0, 12.0]);
    }
}
