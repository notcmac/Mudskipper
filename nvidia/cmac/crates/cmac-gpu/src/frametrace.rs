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
//! host submission this present's copy went as (0: not sent ahead).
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
                      frame_wait_us,heapfeed_us,pso_wait_us,draws,subs_flying,presents_flying,flown\n";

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
        let _ = writeln!(s, ",{draws},{flying},{air},{flown}");
    });
}

/// The present that flew as host submission `flown` landed.
pub(crate) fn landed(flown: u64) {
    let Some(t) = trace() else { return };
    let at = t.us(std::time::Instant::now());
    t.add(|s| {
        let _ = writeln!(s, "L,{flown},{at}");
    });
}
