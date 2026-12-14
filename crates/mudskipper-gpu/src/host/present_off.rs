//! The present's work off the line (`MUD_PRESENT_OFF_LINE`; on by default since 2026-12-14 (the user's drive 01:13 with the fps plan's switches: heavy traffic 36 → 43 fps, 1% low 10 → 21; the user: it felt really good);
//! `0` or `off` turns it off; `MUD_AB` can pick it; fps plan 2.2,
//! 2026-12-14).
//!
//! In heavy traffic the line spent 1.8-2.2 ms a frame on the present, about
//! half of it off the processor: recording the copy of the picture into the
//! swap chain's buffer and our overlay, sending that list, DXGI's Present and
//! the frame meter. The title's present returns only once the line has done
//! it (`MUD_SUBMIT_FRAMES=0`), so all of it sits between our last submission
//! of a frame and the title's first of the next.
//!
//! With the switch the line keeps only what has to be in its order: the
//! order mark, an empty list sent on the drawing queue behind everything the
//! frame drew (`Host::order_mark`), whose value the present queue's copy
//! waits for on the card. The rest goes to a thread of its own
//! ("mudskipper-present"): the whole of `Host::present_planes` with that mark
//! as its [`super::present_queue::AFTER`], so its list is never marked again
//! there and runs on the present queue, as every present's list does with the
//! swap chain on it. The card's order is the one it was: the copy waits for
//! the mark; the swap chain's buffers are written on its own queue alone (the
//! device was lost on 2026-12-12 when they were written elsewhere).
//!
//! Taken only where nothing else orders the presents: the present queue holds
//! the swap chain, the upscaler is in place (else the line waits for the copy
//! for the steering's sample, and pacing holds the Present), one plane, no
//! frame generation or gap frames of ours (their thread presents: what this
//! thread holds goes first, [`drain`]), not NVIDIA's frame generation. Never
//! more than one present waiting here: the line waits for the one before
//! (counted) before it hands over the next. No card wait is added anywhere,
//! so a late or failed present here cannot stop the drawing queue.
//!
//! Checks, a line every 5 s: presents handed over, the line's part, its waits
//! for the one before, how long a present waited for this thread to begin it
//! (while the copy has not been sent the drawing queue may have gone on), and
//! this thread's time per present; presents that failed here.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Condvar, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::ID3D12Resource;
use windows::core::Interface;

use super::Host;

/// On or off for the run, or `MUD_AB`'s bit.
fn bit() -> &'static Result<bool, u32> {
    static BIT: OnceLock<Result<bool, u32>> = OnceLock::new();
    BIT.get_or_init(|| match crate::ab::bit("MUD_PRESENT_OFF_LINE") {
        Some(bit) => Err(bit),
        None => Ok(wanted(std::env::var("MUD_PRESENT_OFF_LINE").ok().as_deref())),
    })
}

/// `MUD_PRESENT_OFF_LINE`'s value: on unset, off for `0` or `off`
/// ([`crate::switch::on_unless_off`]; on by default since 2026-12-14 (the user's drive 01:13 with the fps plan's switches: heavy traffic 36 → 43 fps, 1% low 10 → 21; the user: it felt really good)). Pure.
fn wanted(value: Option<&str>) -> bool {
    crate::switch::on_unless_off(value)
}

/// Whether presents go off the line now.
fn on() -> bool {
    match bit() {
        Ok(on) => *on,
        Err(bit) => crate::ab::on(*bit),
    }
}

/// Whether the run may hand presents over at all (the thread is started for
/// the first): one load after the first call.
fn ever() -> bool {
    matches!(bit(), Ok(true) | Err(_))
}

thread_local! {
    /// Set on this module's thread: its presents are never taken by our
    /// frame generation's thread (`multi::taken`), which would send on the
    /// drawing queue out of the line's order.
    static HERE: Cell<bool> = const { Cell::new(false) };
}

/// Whether the calling thread is the one presenting off the line.
pub(crate) fn on_thread() -> bool {
    HERE.with(Cell::get)
}

/// A present handed over: the picture, its state, the frame, the order
/// mark's value on the host fence (0: none needed), and when it was handed.
struct Job {
    texture: ID3D12Resource,
    state: u32,
    frame: u64,
    mark: u64,
    handed: Instant,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Job {}

#[derive(Default)]
struct Shared {
    job: Option<Job>,
    /// The thread is presenting one.
    busy: bool,
}

static SHARED: Mutex<Shared> = Mutex::new(Shared { job: None, busy: false });
/// Told when a job is handed over, and when one is done.
static MOVED: Condvar = Condvar::new();
/// Whether the thread was started.
static STARTED: AtomicBool = AtomicBool::new(false);

fn shared() -> std::sync::MutexGuard<'static, Shared> {
    SHARED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Waits until nothing handed over is waiting or being presented (before a
/// present that goes another way, so the order of presents is kept).
pub(crate) fn drain() {
    if !STARTED.load(Relaxed) {
        return;
    }
    let mut s = shared();
    while s.job.is_some() || s.busy {
        s = MOVED.wait(s).unwrap_or_else(PoisonError::into_inner);
    }
}

/// Whether a present of this kind may go off the line now (see the module's
/// notes). Pure but for what it is given.
fn takes(on: bool, one_plane: bool, swap_chain_ours: bool, upscaler: bool, ours_generate: bool, nvidia: bool, pacing: bool) -> bool {
    on && one_plane && swap_chain_ours && upscaler && !ours_generate && !nvidia && !pacing
}

/// Whether our frame generation or gap frames may take the game's present
/// (`multi::taken`): then its thread presents, and none go here.
fn ours_generate() -> bool {
    (crate::live::FRAMEGEN.get() && crate::interp::on() && crate::framegen::ready()) || super::multi::gaps_on()
}

/// On the line, for the game's present of `texture` (in `state`) as frame
/// `frame`: hands it to the thread and returns what the present returns
/// (`Some(false)`: shown, not known black), or `None` where it goes the usual
/// way (what the thread held is presented first).
pub(crate) fn show(host: &Host, texture: &ID3D12Resource, state: u32, overlay: bool, frame: u64) -> Option<Option<bool>> {
    if !ever() {
        return None;
    }
    let take = takes(
        on(),
        !overlay,
        super::present_queue::swap_chain_ours(),
        crate::framegen::ready(),
        ours_generate(),
        crate::nv::dlssg::asked(),
        super::multi::pacing(),
    );
    if !take {
        drain();
        return None;
    }
    let began = Instant::now();
    if !start() {
        return None;
    }
    // One at a time: the one before presented first (counted: the thread is
    // behind).
    {
        let mut s = shared();
        if s.job.is_some() || s.busy {
            let waited = Instant::now();
            while s.job.is_some() || s.busy {
                s = MOVED.wait(s).unwrap_or_else(PoisonError::into_inner);
            }
            STATS[WAITS].fetch_add(1, Relaxed);
            STATS[WAITED_US].fetch_add(waited.elapsed().as_micros() as u64, Relaxed);
        }
    }
    // In the line's order on the drawing queue: what the copy waits for.
    let mark = host.order_mark();
    {
        let mut s = shared();
        s.job = Some(Job { texture: texture.clone(), state, frame, mark, handed: Instant::now() });
    }
    MOVED.notify_all();
    STATS[HANDED].fetch_add(1, Relaxed);
    STATS[LINE_US].fetch_add(began.elapsed().as_micros() as u64, Relaxed);
    Some(Some(false))
}

/// Since the last line: presents handed over, the line's microseconds for
/// them, the line's waits for the one before and their microseconds, the
/// microseconds presents waited for this thread to begin them and the most,
/// this thread's microseconds and the most, presents that failed here.
static STATS: [AtomicU64; 9] = [const { AtomicU64::new(0) }; 9];
const HANDED: usize = 0;
const LINE_US: usize = 1;
const WAITS: usize = 2;
const WAITED_US: usize = 3;
const LAG_US: usize = 4;
const LAG_MOST_US: usize = 5;
const OWN_US: usize = 6;
const OWN_MOST_US: usize = 7;
const FAILED: usize = 8;

/// Starts the thread once; whether it runs (else every present goes the
/// usual way).
fn start() -> bool {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let Some(host) = super::host() else { return };
        let spawned = std::thread::Builder::new().name("mudskipper-present".into()).spawn(move || work(host));
        match spawned {
            Ok(_) => {
                STARTED.store(true, Relaxed);
                tracing::info!(
                    "the present's copy, overlay and Present on a thread of their own; the line sends only the order mark (MUD_PRESENT_OFF_LINE)"
                );
            }
            Err(e) => tracing::warn!(error = %e, "MUD_PRESENT_OFF_LINE: no thread for the presents"),
        }
    });
    STARTED.load(Relaxed)
}

fn work(host: &'static Host) {
    HERE.with(|h| h.set(true));
    // The line waits for this thread (its next present): nothing here waits
    // for the line (a send's `before_sync`, a settle), as with every thread
    // the line waits for.
    crate::queue::no_drain_here();
    // (Waited for by the title through the line, as the line was: kept on
    // the fast cores at the helpers' priority.)
    crate::cores::keep_on_fast_cores("mudskipper-present");
    let mut said = Instant::now();
    loop {
        let job = {
            let mut s = shared();
            loop {
                if let Some(job) = s.job.take() {
                    s.busy = true;
                    break job;
                }
                s = MOVED.wait(s).unwrap_or_else(PoisonError::into_inner);
            }
        };
        let lag = job.handed.elapsed().as_micros() as u64;
        STATS[LAG_US].fetch_add(lag, Relaxed);
        STATS[LAG_MOST_US].fetch_max(lag, Relaxed);
        let began = Instant::now();
        // The mark sent by the line (0: none needed): never marked again here.
        super::present_queue::AFTER.with(|a| a.set(Some((host.fence.as_raw() as usize, job.mark))));
        // (A panic here must not leave the line waiting for this thread.)
        let shown = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            host.present_planes(&job.texture, job.state, None, job.frame)
        }))
        .unwrap_or_else(|_| {
            tracing::error!(frame = job.frame, "MUD_PRESENT_OFF_LINE: the present panicked on its thread");
            None
        });
        super::present_queue::AFTER.with(|a| a.set(None));
        if shown.is_none() {
            STATS[FAILED].fetch_add(1, Relaxed);
        }
        let own = began.elapsed().as_micros() as u64;
        STATS[OWN_US].fetch_add(own, Relaxed);
        STATS[OWN_MOST_US].fetch_max(own, Relaxed);
        drop(job);
        shared().busy = false;
        MOVED.notify_all();
        if said.elapsed() >= Duration::from_secs(5) {
            say();
            said = Instant::now();
        }
    }
}

/// The line every 5 s.
fn say() {
    let take = |i: usize| STATS[i].swap(0, Relaxed);
    let handed = take(HANDED);
    if handed == 0 {
        return;
    }
    let n = handed as f64;
    let ms = |us: u64| us as f64 / 1000.0;
    tracing::info!(
        "MUD_PRESENT_OFF_LINE ({}), the last 5 s: {handed} presents handed over; the line {:.3} ms each; it waited for the one before {} times, {:.2} ms in all; \
         a present waited {:.3} ms on average for this thread to begin it (most {:.2}); this thread {:.3} ms each (most {:.2}); {} failed here",
        if on() { "on" } else { "off this phase" },
        ms(take(LINE_US)) / n,
        take(WAITS),
        ms(take(WAITED_US)),
        ms(take(LAG_US)) / n,
        ms(take(LAG_MOST_US)),
        ms(take(OWN_US)) / n,
        ms(take(OWN_MOST_US)),
        take(FAILED),
    );
}

#[cfg(test)]
mod tests {
    use super::{takes, wanted};

    /// on by default since 2026-12-14 (the user's drive 01:13 with the fps plan's switches: heavy traffic 36 → 43 fps, 1% low 10 → 21; the user: it felt really good).
    #[test]
    fn on_by_default_unless_off() {
        assert!(wanted(None), "unset: on");
        assert!(wanted(Some("")));
        assert!(!wanted(Some("0")));
        assert!(!wanted(Some(" off ")));
        assert!(wanted(Some("1")));
        assert!(wanted(Some(" on ")));
    }

    /// Only the plain present of the game's picture goes off the line: with
    /// the swap chain on the present queue, the upscaler in place, one plane,
    /// and nothing of our frame generation, NVIDIA's or a pacer's.
    #[test]
    fn only_the_plain_present_goes_off_the_line() {
        assert!(takes(true, true, true, true, false, false, false));
        assert!(!takes(false, true, true, true, false, false, false), "switched off");
        assert!(!takes(true, false, true, true, false, false, false), "two planes");
        assert!(!takes(true, true, false, true, false, false, false), "the swap chain on the drawing queue: the copy goes there in order");
        assert!(!takes(true, true, true, false, false, false, false), "no upscaler: the line waits for the copy, pacing may hold");
        assert!(!takes(true, true, true, true, true, false, false), "our frame generation presents");
        assert!(!takes(true, true, true, true, false, true, false), "NVIDIA's frame generation");
        assert!(!takes(true, true, true, true, false, false, true), "the pacer's own presents");
    }

    /// With nothing handed over, the line never waits to drain.
    #[test]
    fn draining_without_the_thread_returns_at_once() {
        super::drain();
    }
}
