//! Even presentation (`MUD_PRESENT_PACE`; off by default; A/B-able with
//! `MUD_AB`), with frame generation off.
//!
//! Why (docs/amd-upgrade/plan-systems.md, F1 and M1): in heavy scenes the
//! frames come long and short in turn, 38-56 ms then 19-25 ms (88-89 % of
//! consecutive frames on opposite sides of the mean, sd about 10 ms on a
//! 29-32 ms mean), so the 1 % lows (p99 50-53 ms) are the long frames, not
//! the average. After a short frame our line mostly stands idle, waiting
//! for the title's next submissions.
//!
//! What it does: a frame's Present waits until the frame before has been
//! shown `strength` (0.9) of the average time between shown frames, at most
//! 0.4 of that average and at most 12 ms. "Shown" here is when the card has
//! run the frame's copy into the swap chain's buffer and our Present was
//! made, whichever is later: the screen cannot show it sooner. Three rules
//! keep it from costing frames or latency:
//!
//! - It waits only while nothing stands in our line behind the present (no
//!   submission, signal, wait or present of the title's), and ends the
//!   moment something comes ([`hold_while`]): the line does nothing else
//!   meanwhile anyway, and no work of the title's is put behind it. The
//!   title's own frame is not held: only when its picture is shown.
//! - It does not wait while the frame before is not on the card yet: then the
//!   card, not the Present, decides when this one shows.
//! - A frame that is late is never held, and a hitch (over 250 ms) does not
//!   move the average.
//!
//! What it measures, whether it holds or not (`MUD_PRESENT_PACE=watch`, or
//! any phase of `MUD_AB` naming it): a thread of its own ("mudskipper-shown")
//! waits for each present's copy on the card (the host's fence) and notes
//! when the frame was shown as above; every 5 s a log line gives those
//! intervals by phase (mean, 50th, 90th and 99th percentiles, the 1 % low as
//! 1000 / p99) beside the intervals of the Present calls, which the frame
//! lines and the recording's 1 % low time. Shown times ignore the display's
//! refresh (a frame shows at the next one) and the compositor.
//!
//! `MUD_PRESENT_PACE`: unset or `0`, off (nothing runs); `watch`, measured
//! only; `1` or `on`, paced at 0.9; a number from 0.5 to 1.0, paced at that
//! share of the average (`1.0`: as even as can be, the most latency).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, LazyLock, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// What `MUD_PRESENT_PACE` asks for.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Asked {
    Off,
    Watch,
    Pace(f64),
}

/// The share of the average interval a frame waits for by default.
const STRENGTH: f64 = 0.9;
/// The least share that may be asked for.
const LEAST_STRENGTH: f64 = 0.5;

/// `MUD_PRESENT_PACE`'s value as [`Asked`] (`None`: not understood; off).
fn parse(value: Option<&str>) -> Option<Asked> {
    match value.map(str::trim) {
        None | Some("" | "0" | "off") => Some(Asked::Off),
        Some("watch") => Some(Asked::Watch),
        Some("1" | "on") => Some(Asked::Pace(STRENGTH)),
        Some(v) => v.parse::<f64>().ok().filter(|s| (LEAST_STRENGTH..=1.0).contains(s)).map(Asked::Pace),
    }
}

fn asked() -> Asked {
    static ASKED: OnceLock<Asked> = OnceLock::new();
    *ASKED.get_or_init(|| {
        let value = std::env::var("MUD_PRESENT_PACE").ok();
        let asked = parse(value.as_deref()).unwrap_or_else(|| {
            tracing::warn!(
                value = value.as_deref().unwrap_or(""),
                "MUD_PRESENT_PACE: expected 0, watch, 1 or a share from 0.5 to 1.0; off"
            );
            Asked::Off
        });
        if asked != Asked::Off {
            tracing::info!(?asked, "even presentation (MUD_PRESENT_PACE)");
        }
        asked
    })
}

/// Its bit among the switches `MUD_AB` changes, if it names it.
fn ab_bit() -> Option<u32> {
    static BIT: OnceLock<Option<u32>> = OnceLock::new();
    *BIT.get_or_init(|| crate::ab::bit("MUD_PRESENT_PACE"))
}

/// Whether shown times are measured: asked for, or named in `MUD_AB`.
fn watching() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| asked() != Asked::Off || ab_bit().is_some())
}

/// The share frames are held to now (`None`: not held now).
fn strength_now() -> Option<f64> {
    let strength = match asked() {
        Asked::Pace(s) => s,
        _ => STRENGTH,
    };
    match ab_bit() {
        Some(bit) => crate::ab::on(bit).then_some(strength),
        None => matches!(asked(), Asked::Pace(_)).then_some(strength),
    }
}

/// The share of a new interval in the average.
const FOLLOW: f64 = 0.125;
/// An interval longer than this (a hitch, a load, a pause) leaves the
/// average as it is.
const PAUSE: Duration = Duration::from_millis(250);
/// A frame is held at most this share of the average interval…
const HOLD_SHARE: f64 = 0.4;
/// …and at most this long.
const HOLD_MOST: Duration = Duration::from_millis(12);
/// How often a held present looks whether the line has work.
const LOOK: Duration = Duration::from_micros(250);

/// The average interval between shown frames after one more, `sample`.
/// One out of bounds counts as twice or half the average at most.
fn average(was: Option<Duration>, sample: Duration) -> Option<Duration> {
    if sample.is_zero() || sample > PAUSE {
        return was;
    }
    Some(match was {
        None => sample,
        Some(was) => was.mul_f64(1.0 - FOLLOW) + sample.clamp(was / 2, was * 2).mul_f64(FOLLOW),
    })
}

/// How long a frame waits whose Present is ready `since` after the frame
/// before was shown: to `strength` of the `average` interval, never more
/// than [`HOLD_SHARE`] of it nor [`HOLD_MOST`]; nothing without an average.
fn hold_for(since: Duration, average: Option<Duration>, strength: f64) -> Duration {
    let Some(average) = average else {
        return Duration::ZERO;
    };
    let cap = average.mul_f64(HOLD_SHARE).min(HOLD_MOST);
    average.mul_f64(strength).saturating_sub(since).min(cap)
}

/// Holds until `due`, a little at a time, ending as soon as `busy` says
/// there is other work: how long it held, and whether it was cut short.
fn hold_while(due: Instant, busy: impl Fn() -> bool, sleep: impl Fn(Duration)) -> (Duration, bool) {
    let began = Instant::now();
    loop {
        let now = Instant::now();
        if now >= due {
            return (now - began, false);
        }
        if busy() {
            return (now - began, true);
        }
        sleep((due - now).min(LOOK));
    }
}

/// When things happened, as microseconds since the first look (plus one:
/// 0 is "never").
static EPOCH: LazyLock<Instant> = LazyLock::new(Instant::now);

fn micros(at: Instant) -> u64 {
    at.saturating_duration_since(*EPOCH).as_micros() as u64 + 1
}

/// What the line and the thread that notes shown frames share.
struct Shown {
    /// Frames handed to the thread, and of them noted shown.
    handed: AtomicU64,
    noted: AtomicU64,
    /// When the last frame was shown ([`micros`]; 0: none yet), and the
    /// average interval between shown frames (µs; 0: none yet).
    last: AtomicU64,
    average: AtomicU64,
}

static SHOWN: Shown = Shown {
    handed: AtomicU64::new(0),
    noted: AtomicU64::new(0),
    last: AtomicU64::new(0),
    average: AtomicU64::new(0),
};

/// How a present went here, for the thread that notes it.
#[derive(Clone, Copy, Default, Debug)]
pub(super) struct Held {
    /// Pacing was on for it (its phase).
    on: bool,
    /// Microseconds held.
    us: u64,
    /// Cut short by work in the line, or not held for it.
    cut: bool,
    /// Not held: the frame before was not on the card yet.
    behind: bool,
}

/// Before a present's `Present` (frame generation off), on the line's
/// thread: holds it while the frame before was shown too recently and the
/// line has nothing else to do. One load when off.
pub(super) fn hold() -> Held {
    if !watching() {
        return Held::default();
    }
    let Some(strength) = strength_now() else {
        return Held::default();
    };
    let mut held = Held { on: true, ..Held::default() };
    // (With the title's own thread presenting there is no line to look at:
    // it is not held.)
    if !crate::queue::line_on() {
        return held;
    }
    if SHOWN.noted.load(Ordering::Acquire) != SHOWN.handed.load(Ordering::Acquire) {
        held.behind = true;
        return held;
    }
    let (last, average) = (SHOWN.last.load(Ordering::Relaxed), SHOWN.average.load(Ordering::Relaxed));
    if last == 0 || average == 0 {
        return held;
    }
    let now = Instant::now();
    let since = Duration::from_micros(micros(now).saturating_sub(last));
    let want = hold_for(since, Some(Duration::from_micros(average)), strength);
    if want.is_zero() {
        return held;
    }
    let _holding = crate::timeline::span("the present waits for its turn (MUD_PRESENT_PACE)");
    let (took, cut) = hold_while(now + want, crate::queue::line_waiting, super::multi::precise_sleep);
    held.us = took.as_micros() as u64;
    held.cut = cut;
    held
}

/// A present to note: the host fence's value once its copy has run (0: it
/// had run already), when its `Present` was made, and how it was held.
struct Pending {
    copied: u64,
    called: Instant,
    held: Held,
}

static PENDING: Mutex<VecDeque<Pending>> = Mutex::new(VecDeque::new());
static MORE: Condvar = Condvar::new();

/// After a present's `Present` succeeded, on the line's thread: its copy
/// ran or runs at the host fence's value `copied` (0: it had run).
pub(super) fn presented(copied: u64, held: Held) {
    if !watching() {
        return;
    }
    static STARTED: OnceLock<bool> = OnceLock::new();
    let started = *STARTED.get_or_init(|| {
        std::thread::Builder::new()
            .name("mudskipper-shown".into())
            .spawn(note)
            .inspect_err(|e| tracing::warn!(error = %e, "no thread to note shown frames (MUD_PRESENT_PACE)"))
            .is_ok()
    });
    if !started {
        return;
    }
    SHOWN.handed.fetch_add(1, Ordering::AcqRel);
    let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    pending.push_back(Pending { copied, called: Instant::now(), held });
    drop(pending);
    MORE.notify_one();
}

/// The thread that notes when frames were shown, and says so every
/// [`SAY_EVERY`].
fn note() {
    use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
    crate::cores::keep_on_fast_cores("mudskipper-shown");
    let Some(host) = super::host() else {
        return;
    };
    // SAFETY: a plain auto-reset event of this thread's.
    let event = unsafe { CreateEventW(None, false, false, None) }.ok();
    let mut log = Log::default();
    let mut last_called: Option<Instant> = None;
    loop {
        let p = {
            let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if let Some(p) = pending.pop_front() {
                    break p;
                }
                pending = MORE.wait(pending).unwrap_or_else(|e| e.into_inner());
            }
        };
        // SAFETY: our fence, read; an event of this thread's for a value
        // that the queue's signal behind the copy reaches (a second at most:
        // a card that stopped does not stop the notes).
        let ran = unsafe {
            if p.copied == 0 || host.fence.GetCompletedValue() >= p.copied {
                p.called
            } else {
                match &event {
                    Some(e) if host.fence.SetEventOnCompletion(p.copied, *e).is_ok() => {
                        WaitForSingleObject(*e, 1000);
                        Instant::now()
                    }
                    _ => p.called,
                }
            }
        };
        let shown = ran.max(p.called);
        let was = SHOWN.last.swap(micros(shown), Ordering::Relaxed);
        if was != 0 {
            let interval = Duration::from_micros(micros(shown).saturating_sub(was));
            let before = match SHOWN.average.load(Ordering::Relaxed) {
                0 => None,
                us => Some(Duration::from_micros(us)),
            };
            let after = average(before, interval);
            SHOWN.average.store(after.map_or(0, |d| d.as_micros() as u64), Ordering::Relaxed);
            let called = last_called.map(|c| p.called.saturating_duration_since(c));
            log.add(p.held, interval, called);
        }
        last_called = Some(p.called);
        SHOWN.noted.fetch_add(1, Ordering::AcqRel);
        log.say_if_due();
    }
}

/// How often the line is said.
const SAY_EVERY: Duration = Duration::from_secs(5);

/// One phase's frames since the line before.
#[derive(Default)]
struct Phase {
    /// Intervals between shown frames, and between Present calls (ms).
    shown: Vec<f32>,
    called: Vec<f32>,
    held: u64,
    held_us: u64,
    held_most: u64,
    cut: u64,
    behind: u64,
}

impl Phase {
    fn add(&mut self, held: Held, interval: Duration, called: Option<Duration>) {
        if interval > PAUSE {
            return;
        }
        self.shown.push(interval.as_secs_f32() * 1e3);
        if let Some(c) = called.filter(|c| *c <= PAUSE) {
            self.called.push(c.as_secs_f32() * 1e3);
        }
        if held.us > 0 {
            self.held += 1;
            self.held_us += held.us;
            self.held_most = self.held_most.max(held.us);
        }
        self.cut += u64::from(held.cut);
        self.behind += u64::from(held.behind);
    }

    /// The phase's words, `None` without frames.
    fn text(&self, name: &str) -> Option<String> {
        let shown = spread(&self.shown)?;
        let called = spread(&self.called).unwrap_or_default();
        let frames = self.shown.len() as f64;
        Some(format!(
            "{name} {} frames: shown on the card every {:.1} ms (50th {:.1}, 90th {:.1}, 99th {:.1}, sd {:.1}; 1% low {:.0} fps), \
             the Present calls every {:.1} ms (99th {:.1}; 1% low {:.0} fps); held {} ({:.2} ms a frame, the most {:.1} ms), \
             cut short or not held for the line's work {}, not held as the frame before was not on the card yet {}",
            self.shown.len(),
            shown.mean,
            shown.p50,
            shown.p90,
            shown.p99,
            shown.sd,
            low(shown.p99),
            called.mean,
            called.p99,
            low(called.p99),
            self.held,
            self.held_us as f64 / 1e3 / frames,
            self.held_most as f64 / 1e3,
            self.cut,
            self.behind,
        ))
    }
}

/// The 1 % low, in frames a second, of intervals whose 99th percentile is
/// `p99` ms.
fn low(p99: f32) -> f32 {
    if p99 > 0.0 { 1000.0 / p99 } else { 0.0 }
}

/// Mean, percentiles and standard deviation of intervals (ms).
#[derive(Clone, Copy, Default, Debug, PartialEq)]
struct Spread {
    mean: f32,
    p50: f32,
    p90: f32,
    p99: f32,
    sd: f32,
}

fn spread(values: &[f32]) -> Option<Spread> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(f32::total_cmp);
    let at = |q: f32| sorted[((sorted.len() - 1) as f32 * q).round() as usize];
    let mean = sorted.iter().sum::<f32>() / sorted.len() as f32;
    let sd = (sorted.iter().map(|v| (v - mean) * (v - mean)).sum::<f32>() / sorted.len() as f32).sqrt();
    Some(Spread { mean, p50: at(0.5), p90: at(0.9), p99: at(0.99), sd })
}

/// The frames since the line before, by phase.
struct Log {
    on: Phase,
    off: Phase,
    since: Instant,
}

impl Default for Log {
    fn default() -> Self {
        Log { on: Phase::default(), off: Phase::default(), since: Instant::now() }
    }
}

impl Log {
    fn add(&mut self, held: Held, interval: Duration, called: Option<Duration>) {
        let phase = if held.on { &mut self.on } else { &mut self.off };
        phase.add(held, interval, called);
    }

    fn say_if_due(&mut self) {
        if self.since.elapsed() < SAY_EVERY {
            return;
        }
        let parts: Vec<String> =
            [self.on.text("paced"), self.off.text("not paced")].into_iter().flatten().collect();
        if !parts.is_empty() {
            tracing::info!("even presentation (MUD_PRESENT_PACE), the last {} s: {}", SAY_EVERY.as_secs(), parts.join("; "));
        }
        *self = Log::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: f64) -> Duration {
        Duration::from_secs_f64(n / 1e3)
    }

    #[test]
    fn the_switch_is_off_unless_asked_and_takes_a_share() {
        assert_eq!(parse(None), Some(Asked::Off));
        assert_eq!(parse(Some("0")), Some(Asked::Off));
        assert_eq!(parse(Some(" watch ")), Some(Asked::Watch));
        assert_eq!(parse(Some("1")), Some(Asked::Pace(STRENGTH)));
        assert_eq!(parse(Some("on")), Some(Asked::Pace(STRENGTH)));
        assert_eq!(parse(Some("1.0")), Some(Asked::Pace(1.0)));
        assert_eq!(parse(Some("0.75")), Some(Asked::Pace(0.75)));
        assert_eq!(parse(Some("0.3")), None);
        assert_eq!(parse(Some("fast")), None);
    }

    #[test]
    fn the_average_follows_slowly_and_leaves_out_hitches() {
        assert_eq!(average(None, ms(20.0)), Some(ms(20.0)));
        let a = average(Some(ms(20.0)), ms(30.0)).unwrap();
        assert!((a.as_secs_f64() * 1e3 - 21.25).abs() < 0.01, "{a:?}");
        // A hitch moves nothing; one far out counts as twice the average.
        assert_eq!(average(Some(ms(20.0)), ms(400.0)), Some(ms(20.0)));
        let b = average(Some(ms(20.0)), ms(200.0)).unwrap();
        assert!((b.as_secs_f64() * 1e3 - 22.5).abs() < 0.01, "{b:?}");
        assert_eq!(average(Some(ms(20.0)), Duration::ZERO), Some(ms(20.0)));
    }

    #[test]
    fn a_frame_waits_only_when_early_and_never_past_the_cap() {
        // No average yet, or late: no wait.
        assert_eq!(hold_for(ms(5.0), None, 0.9), Duration::ZERO);
        assert_eq!(hold_for(ms(40.0), Some(ms(33.0)), 0.9), Duration::ZERO);
        assert_eq!(hold_for(ms(29.8), Some(ms(33.0)), 0.9), Duration::ZERO);
        // Early: to 0.9 of the average.
        let h = hold_for(ms(22.0), Some(ms(33.0)), 0.9);
        assert!((h.as_secs_f64() * 1e3 - 7.7).abs() < 0.01, "{h:?}");
        // Capped at 0.4 of the average, and at 12 ms.
        let h = hold_for(ms(1.0), Some(ms(20.0)), 1.0);
        assert!((h.as_secs_f64() * 1e3 - 8.0).abs() < 0.01, "{h:?}");
        assert_eq!(hold_for(ms(1.0), Some(ms(50.0)), 1.0), HOLD_MOST);
    }

    /// Frames whose Presents come long and short in turn, the card idle
    /// (each shows when its Present is made), the line idle after each:
    /// paced, the intervals shown are far more even, their mean the same.
    #[test]
    fn long_and_short_frames_in_turn_come_out_even_with_the_same_mean() {
        let ready: Vec<f64> = (0..400).scan(0.0, |t, i| {
            *t += if i % 2 == 0 { 45.0 } else { 22.0 };
            Some(*t)
        }).collect();
        let run = |strength: Option<f64>| {
            let (mut last, mut avg): (Option<f64>, Option<Duration>) = (None, None);
            let mut shown = Vec::new();
            let mut held_most: f64 = 0.0;
            for &r in &ready {
                let hold = match (strength, last) {
                    (Some(s), Some(l)) => hold_for(ms(r - l), avg, s).as_secs_f64() * 1e3,
                    _ => 0.0,
                };
                held_most = held_most.max(hold);
                let at = r + hold;
                if let Some(l) = last {
                    avg = average(avg, ms(at - l));
                    shown.push((at - l) as f32);
                }
                last = Some(at);
            }
            (spread(&shown[100..]).unwrap(), held_most)
        };
        let (before, _) = run(None);
        let (after, held_most) = run(Some(STRENGTH));
        assert!((before.sd - 11.5).abs() < 0.1, "{before:?}");
        assert!(after.sd < 0.4 * before.sd, "{after:?} against {before:?}");
        assert!(after.p99 < before.p99 - 5.0, "{after:?} against {before:?}");
        // The same frames: the mean is the same, give or take the start.
        assert!((after.mean - before.mean).abs() < 0.2, "{after:?} against {before:?}");
        // (At most the cap: 12 ms here, under 0.4 of the 33.5 ms average.)
        assert!(held_most > 5.0 && held_most <= HOLD_MOST.as_secs_f64() * 1e3, "{held_most}");
    }

    /// Frames that come evenly are never held, whatever their rate.
    #[test]
    fn even_frames_are_not_held() {
        let mut avg = None;
        for i in 0..200 {
            let interval = if i % 7 == 0 { 30.5 } else { 30.0 };
            assert_eq!(hold_for(ms(interval), avg, STRENGTH), Duration::ZERO, "frame {i}");
            avg = average(avg, ms(interval));
        }
    }

    #[test]
    fn a_hold_ends_at_once_when_the_line_has_work() {
        let began = Instant::now();
        let (took, cut) = hold_while(began + Duration::from_millis(500), || true, std::thread::sleep);
        assert!(cut);
        assert!(took < Duration::from_millis(100), "{took:?}");
        let (took, cut) = hold_while(Instant::now() + Duration::from_millis(3), || false, std::thread::sleep);
        assert!(!cut);
        assert!(took >= Duration::from_millis(3), "{took:?}");
        // Work that comes in the middle ends it then.
        let calls = std::cell::Cell::new(0);
        let (_, cut) = hold_while(
            Instant::now() + Duration::from_millis(500),
            || {
                calls.set(calls.get() + 1);
                calls.get() > 3
            },
            |_| {},
        );
        assert!(cut);
        assert_eq!(calls.get(), 4);
    }

    #[test]
    fn the_spread_and_the_low_are_those_of_the_intervals() {
        let values: Vec<f32> = (1..=100).map(|v| v as f32).collect();
        let s = spread(&values).unwrap();
        assert_eq!((s.p50, s.p90, s.p99), (51.0, 90.0, 99.0));
        assert!((s.mean - 50.5).abs() < 1e-4);
        assert!((low(s.p99) - 1000.0 / 99.0).abs() < 1e-4);
        assert_eq!(spread(&[]), None);
        assert_eq!(low(0.0), 0.0);
    }

    #[test]
    fn a_phase_counts_holds_and_leaves_out_pauses() {
        let mut phase = Phase::default();
        let held = Held { on: true, us: 7_000, cut: false, behind: false };
        phase.add(held, ms(30.0), Some(ms(23.0)));
        phase.add(Held { on: true, us: 0, cut: true, behind: false }, ms(35.0), Some(ms(44.0)));
        phase.add(Held { on: true, us: 0, cut: false, behind: true }, ms(400.0), None);
        assert_eq!(phase.shown.len(), 2);
        assert_eq!((phase.held, phase.held_us, phase.held_most, phase.cut, phase.behind), (1, 7_000, 7_000, 1, 0));
        let text = phase.text("paced").unwrap();
        assert!(text.starts_with("paced 2 frames: shown on the card every 32.5 ms"), "{text}");
        assert!(Phase::default().text("paced").is_none());
    }
}
