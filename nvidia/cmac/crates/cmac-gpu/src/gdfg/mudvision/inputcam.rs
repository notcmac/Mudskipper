//! M4 input camera (interfaces §1.17, L26): slides turn with the newest mouse input, so a turn starts on a slide
//! and not on the next real frame. Objects still move by N+1's motion; only the view turns.
//!
//! Behind `CMAC_AMD_MUDVISION_INPUT_CAM` (off by default) and the master ([`super::on`]); off, every tap returns
//! at once and [`rotation_for`] is `None`, so the mouse path and the slides are as without M4.
//!
//! How it works [design]:
//! - The mouse taps (cmac-hle `mousehook.rs`, beside Frame Warp's) add every raw count to a running total
//!   ([`record_mouse_counts`]), mark each time the title takes the counts for its camera ([`mark_consumed`], with the
//!   counts-to-radians `scale` the hook already works out for Frame Warp), and note counts the title dropped
//!   ([`discard_mouse`]: menus, the weapon wheel, a stale take).
//! - Each frame is tied to the take that fed its camera ([`camera_read`], from `camera::read_at` with the frame
//!   the read belongs to): the newest take at or before the frame's **first** camera read. Later reads of the same
//!   frame (a second velocity pass) keep that tie, so a take made after the frame's camera was built never
//!   becomes its base.
//! - A slide of N toward N+1 ([`rotation_toward`]) turns by the counts since **N+1's own** take (N+1's picture
//!   already holds everything up to it), minus the counts dropped since, times the newest scale: yaw right and
//!   pitch up, in radians, the title's own convention (`mousehook.rs` `look_returned`). No tie for N+1 yet:
//!   no turn (counted in 1015's aux). [`rotation_for`] (no frame given) uses the newest tied frame.
//! - Snap-back (the step back when the real frame N+1, which lacks that input, lands) is bounded three ways:
//!   the turn is capped at [`MAX_TURN_RAD`]; it fades out for slides more than [`FADE_FROM`] real intervals past the
//!   base (late slides ease to the real camera); and [`blend_to_next`] eases later slides (fraction `a` → 1) toward
//!   N+1's own camera.
//! - The shader (`inputcam.hlsl`) shifts the sampling position by [`uv_offset`] (a small-angle turn at the screen
//!   centre; revealed edges are stretched by the clamp sampler). The HUD is never moved (the slide pass keeps N's
//!   HUD pixels).
//! - Black box: 1015 `mudvision_inputcam` every 5 s (turns, capped, snapback_px_p99, frames; aux = slides that
//!   found no tie for their N+1, clamped to u16).
//!
//! The cmac-hle taps reach this file through three `extern "C"` entry points (`cmac_mudvision_inputcam_*`):
//! `gdfg` is a private module of cmac-gpu, so its `pub` functions are not reachable from another crate.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use super::frame::FrameId;

/// The largest extra turn a slide gets (radians, about 2°) [design]: a fast flick is followed this far, no more.
pub(crate) const MAX_TURN_RAD: f32 = 0.035;
/// A slide more than this many real intervals past the base fades its turn out ...
pub(crate) const FADE_FROM: f32 = 2.0;
/// ... to nothing at this many (a stall or a late slide shows the real camera).
pub(crate) const FADE_TO: f32 = 3.0;
/// Takes kept (a camera read older than the oldest finds no base).
const MARKS: usize = 16;
/// Frames whose tie is kept (the frame ring holds 4; slides only ask for N+1).
const FED: usize = 8;
/// The black-box window.
const WINDOW: Duration = Duration::from_secs(5);
/// Snap-back samples kept per window.
const SNAP_SAMPLES: usize = 2048;

/// Every raw count recorded (x, y), from the mouse thread. Written only while [`wanted`].
static COUNTS: [AtomicI64; 2] = [AtomicI64::new(0), AtomicI64::new(0)];

static BOOK: LazyLock<Mutex<Book>> = LazyLock::new(|| Mutex::new(Book::default()));

/// M4 is asked for and Mud-Vision runs (AMD only: `on()` is false on any other card).
#[inline]
fn wanted() -> bool {
    super::on() && super::config().input_cam
}

fn book() -> std::sync::MutexGuard<'static, Book> {
    BOOK.lock().unwrap_or_else(|e| e.into_inner())
}

fn counts_now() -> [i64; 2] {
    [COUNTS[0].load(Ordering::Relaxed), COUNTS[1].load(Ordering::Relaxed)]
}

/// The QueryPerformanceCounter clock (the camera reads' clock).
fn qpc_now() -> i64 {
    super::camera::qpc_now()
}

/// Tap in cmac-hle mousehook.rs beside framewarp's (every raw packet); inert when off.
pub fn record_mouse_counts(dx: i32, dy: i32) {
    if (dx == 0 && dy == 0) || !wanted() {
        return;
    }
    COUNTS[0].fetch_add(i64::from(dx), Ordering::Relaxed);
    COUNTS[1].fetch_add(i64::from(dy), Ordering::Relaxed);
}

/// Tap at mousehook.rs:314: the title took the counts for its camera; `scale` is radians per count (x, y), signed
/// so that counts × scale = (yaw right, pitch up). Inert when off.
pub fn mark_consumed(scale: [f32; 2]) {
    if !wanted() {
        return;
    }
    let now = Instant::now();
    let due = {
        let mut b = book();
        b.take(qpc_now(), now, counts_now(), scale);
        b.stats.due(now)
    };
    if let Some((aux, p)) = due {
        super::events::emit(super::events::INPUTCAM, aux, p);
    }
}

/// Tap beside framewarp's `discard_mouse` (mousehook.rs: a stale take, the mouse let go, the weapon wheel): the
/// counts since the last take never reach the title's camera, so no slide turns by them. Inert when off.
/// (Addition to §1.17, see "L26 interface note".)
pub fn discard_mouse() {
    if !wanted() {
        return;
    }
    book().drop_since_last(qpc_now(), Instant::now(), counts_now());
}

/// Frame `frame`'s camera reached the CPU (`camera::read_at`, with the frame the read belongs to and its clock,
/// QPC): the frame is tied to the newest take at or before its first read (later reads keep that tie).
/// (Addition to §1.17, see "L26 interface note"; wave 2: per frame, no longer the newest read of any frame.)
pub(crate) fn camera_read(frame: FrameId, qpc: i64) {
    if wanted() {
        book().bind(frame.0, qpc);
    }
}

/// Yaw/pitch for a slide toward frame `next` (N+1), shown at `at`: the input since N+1's own take, capped,
/// faded (radians: yaw right, pitch up). None: off, N+1 not tied to a take yet (counted), or no turn.
#[cfg_attr(not(test), allow(dead_code))] // (present.rs's `input_turn` switches to it in the integration.)
pub(crate) fn rotation_toward(next: FrameId, at: Instant) -> Option<[f32; 2]> {
    if !wanted() {
        return None;
    }
    let mut b = book();
    let Some(base) = b.base_for(next.0) else {
        b.stats.unbound += 1;
        return None;
    };
    b.rotation_from(base, at, counts_now())
}

/// As [`rotation_toward`] for the newest tied frame (a caller that does not name N+1; while N's slides run,
/// the newest frame read is N+1).
pub(crate) fn rotation_for(at: Instant) -> Option<[f32; 2]> {
    if !wanted() {
        return None;
    }
    let mut b = book();
    let Some(base) = b.fed.back().map(|f| f.base) else {
        b.stats.unbound += 1;
        return None;
    };
    b.rotation_from(base, at, counts_now())
}

/// The turn eased toward N+1's own camera as the slide's fraction `a` nears 1 (full up to a = 0.5, none at
/// a ≥ 1, smoothstep between), so the step when N+1 lands is at most the last slide's eased turn. Pure.
pub(crate) fn blend_to_next(rot: [f32; 2], a: f32) -> [f32; 2] {
    let w = if a.is_finite() { 1.0 - smoothstep(0.5, 1.0, a) } else { 0.0 };
    rot.map(|r| r * w)
}

/// The shader's `input_rot`: the offset (uv) added to a slide pixel's position to find where to sample, for a
/// turn `rot` (yaw right, pitch up; radians) and the projection's scales (`fgcamera::Camera::scale`). Small-angle,
/// exact at the screen centre: a turn right moves the scene left (sample further right), a turn up moves it down
/// (sample further up, v down the screen). Zero for non-finite input. Pure.
pub(crate) fn uv_offset(rot: [f32; 2], proj_scale: [f32; 2]) -> [f32; 2] {
    let o = [rot[0] * proj_scale[0] * 0.5, -rot[1] * proj_scale[1] * 0.5];
    if o.iter().all(|x| x.is_finite()) { o } else { [0.0; 2] }
}

/// The slide pass applied `uv` (the shader's `input_rot`) to a picture `out_size` pixels wide/high: the latest
/// such turn on screen is the snap-back sample taken at the title's next take (event 1015). (Addition to §1.17.)
pub(crate) fn note_applied(uv: [f32; 2], out_size: [f32; 2]) {
    if wanted() {
        book().stats.last_px = px_of(uv, out_size);
    }
}

/// The on-screen length (pixels) of a uv offset. Pure.
fn px_of(uv: [f32; 2], out_size: [f32; 2]) -> u32 {
    let px = (uv[0] * out_size[0]).hypot(uv[1] * out_size[1]);
    if px.is_finite() { px.round().clamp(0.0, u32::MAX as f32) as u32 } else { 0 }
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The age fade: 1 up to `FADE_FROM` real intervals past the base, 0 from `FADE_TO`, linear between. Pure.
fn fade(age: Duration, interval: Option<Duration>) -> f32 {
    let Some(interval) = interval.filter(|i| !i.is_zero()) else { return 1.0 };
    let n = age.as_secs_f32() / interval.as_secs_f32();
    (1.0 - (n - FADE_FROM) / (FADE_TO - FADE_FROM)).clamp(0.0, 1.0)
}

/// Caps a turn's length at [`MAX_TURN_RAD`]; true when it was cut. Pure.
fn cap(rot: [f32; 2]) -> ([f32; 2], bool) {
    let len = rot[0].hypot(rot[1]);
    if len > MAX_TURN_RAD {
        let k = MAX_TURN_RAD / len;
        (rot.map(|r| r * k), true)
    } else {
        (rot, false)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// The title took the counts for its camera.
    Took,
    /// The counts since the last mark were dropped.
    Dropped,
}

#[derive(Clone, Copy, Debug)]
struct Mark {
    kind: Kind,
    qpc: i64,
    at: Instant,
    /// The running count total at the mark.
    counts: [i64; 2],
    /// The running dropped total at the mark.
    dropped: [i64; 2],
    scale: [f32; 2],
}

/// A frame tied to the take that fed its camera.
#[derive(Clone, Copy, Debug)]
struct Fed {
    frame: u64,
    base: Mark,
}

/// The takes and drops, and the window's counts. Pure apart from the clock values handed in.
#[derive(Default)]
struct Book {
    marks: VecDeque<Mark>,
    /// Every count dropped (x, y).
    dropped: [i64; 2],
    /// The real interval (EMA of the gaps between takes).
    interval: Option<Duration>,
    /// The frames tied to their takes, oldest first ([`camera_read`]).
    fed: VecDeque<Fed>,
    /// The newest frame whose first read was seen (tied or not).
    first_read_of: Option<u64>,
    stats: Stats,
}

impl Book {
    fn push(&mut self, m: Mark) {
        if self.marks.len() == MARKS {
            self.marks.pop_front();
        }
        self.marks.push_back(m);
    }

    fn take(&mut self, qpc: i64, at: Instant, counts: [i64; 2], scale: [f32; 2]) {
        if let Some(prev) = self.marks.iter().rev().find(|m| m.kind == Kind::Took) {
            let gap = at.saturating_duration_since(prev.at);
            // Gaps over half a second are pauses, not frames.
            if !gap.is_zero() && gap < Duration::from_millis(500) {
                self.interval = Some(match self.interval {
                    Some(i) => i.mul_f32(0.9) + gap.mul_f32(0.1),
                    None => gap,
                });
            }
        }
        let scale = if scale.iter().all(|s| s.is_finite()) { scale } else { [0.0; 2] };
        self.push(Mark { kind: Kind::Took, qpc, at, counts, dropped: self.dropped, scale });
        self.stats.took();
    }

    fn drop_since_last(&mut self, qpc: i64, at: Instant, counts: [i64; 2]) {
        let since = self.marks.back().map_or([0; 2], |m| [counts[0] - m.counts[0], counts[1] - m.counts[1]]);
        self.dropped = [self.dropped[0] + since[0], self.dropped[1] + since[1]];
        let scale = self.marks.back().map_or([0.0; 2], |m| m.scale);
        self.push(Mark { kind: Kind::Dropped, qpc, at, counts, dropped: self.dropped, scale });
    }

    /// Ties `frame` to the newest take at or before `read_qpc`, on its first read only (a frame already tied, or
    /// older than the newest tied, is left). No take that early: the frame stays untied (a later read of it does
    /// not tie it to a take made after its camera was built).
    fn bind(&mut self, frame: u64, read_qpc: i64) {
        if self.first_read_of.is_some_and(|f| f >= frame) {
            return;
        }
        self.first_read_of = Some(frame);
        let Some(base) = self.marks.iter().rev().find(|m| m.kind == Kind::Took && m.qpc <= read_qpc).copied() else {
            return;
        };
        if self.fed.len() == FED {
            self.fed.pop_front();
        }
        self.fed.push_back(Fed { frame, base });
    }

    /// The take that fed `frame`'s camera, while kept.
    fn base_for(&self, frame: u64) -> Option<Mark> {
        self.fed.iter().rev().find(|f| f.frame == frame).map(|f| f.base)
    }

    /// The turn for a slide shown at `at`, from the take at or before `read_qpc`, with `counts` the total now.
    #[cfg(test)]
    fn rotation(&mut self, read_qpc: i64, at: Instant, counts: [i64; 2]) -> Option<[f32; 2]> {
        let base = *self.marks.iter().rev().find(|m| m.kind == Kind::Took && m.qpc <= read_qpc)?;
        self.rotation_from(base, at, counts)
    }

    /// The turn for a slide shown at `at` from take `base` (the input since it), with `counts` the total now.
    fn rotation_from(&mut self, base: Mark, at: Instant, counts: [i64; 2]) -> Option<[f32; 2]> {
        let scale = self.marks.iter().rev().find(|m| m.kind == Kind::Took)?.scale;
        let c = [
            (counts[0] - base.counts[0]) - (self.dropped[0] - base.dropped[0]),
            (counts[1] - base.counts[1]) - (self.dropped[1] - base.dropped[1]),
        ];
        if c == [0; 2] {
            return None;
        }
        let raw = [c[0] as f32 * scale[0], c[1] as f32 * scale[1]];
        if !raw.iter().all(|r| r.is_finite()) || raw == [0.0; 2] {
            return None;
        }
        let (capped, was_capped) = cap(raw);
        let w = fade(at.saturating_duration_since(base.at), self.interval);
        if w <= 0.0 {
            return None;
        }
        self.stats.turn(was_capped);
        Some(capped.map(|r| r * w))
    }
}

/// The 1015 window.
#[derive(Default)]
struct Stats {
    turns: u64,
    capped: u64,
    frames: u64,
    snap: Vec<u32>,
    /// The latest applied turn on screen (pixels), taken as a snap-back sample at the next take.
    last_px: u32,
    /// Slides that found no tie for their N+1 (1015's aux).
    unbound: u64,
    since: Option<Instant>,
}

impl Stats {
    fn took(&mut self) {
        self.frames += 1;
        if self.snap.len() < SNAP_SAMPLES {
            self.snap.push(self.last_px);
        }
        self.last_px = 0;
    }

    fn turn(&mut self, capped: bool) {
        self.turns += 1;
        self.capped += u64::from(capped);
    }

    /// 1015's aux and words once the window has run 5 s (then a new window), else None.
    fn due(&mut self, now: Instant) -> Option<(u16, [u64; 4])> {
        let since = *self.since.get_or_insert(now);
        if now.saturating_duration_since(since) < WINDOW {
            return None;
        }
        let p99 = super::events::percentiles(&mut self.snap)[3];
        let p = [self.turns, self.capped, u64::from(p99), self.frames];
        let aux = u16::try_from(self.unbound).unwrap_or(u16::MAX);
        *self = Stats { since: Some(now), last_px: self.last_px, ..Stats::default() };
        Some((aux, p))
    }
}

// The cmac-hle taps' entry points (see the module doc). Each forwards to the `pub fn` of the same job.

#[unsafe(no_mangle)]
pub extern "C" fn cmac_mudvision_inputcam_counts(dx: i32, dy: i32) {
    record_mouse_counts(dx, dy);
}

#[unsafe(no_mangle)]
pub extern "C" fn cmac_mudvision_inputcam_consumed(scale_x: f32, scale_y: f32) {
    mark_consumed([scale_x, scale_y]);
}

#[unsafe(no_mangle)]
pub extern "C" fn cmac_mudvision_inputcam_discard() {
    discard_mouse();
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: [f32; 2] = [0.001, -0.001];

    fn t0() -> Instant {
        Instant::now()
    }

    #[test]
    fn taps_are_inert_when_off() {
        // The skeleton/default config: Mud-Vision off on every card.
        assert!(!wanted());
        record_mouse_counts(100, 50);
        assert_eq!(counts_now(), [0, 0]);
        mark_consumed(S);
        discard_mouse();
        camera_read(FrameId(1), 1);
        note_applied([0.1, 0.1], [1000.0, 1000.0]);
        assert!(book().marks.is_empty());
        assert!(book().fed.is_empty());
        assert_eq!(rotation_for(Instant::now()), None);
        assert_eq!(rotation_toward(FrameId(1), Instant::now()), None);
        assert_eq!(book().stats.unbound, 0, "nothing counted when off");
    }

    #[test]
    fn turn_counts_only_input_after_the_reads_take() {
        let t = t0();
        let mut b = Book::default();
        b.take(100, t, [0, 0], S);
        b.take(200, t + Duration::from_millis(16), [10, 0], S); // N+1's take
        // N+1's camera read at 250; 5 more counts since its take.
        let r = b.rotation(250, t + Duration::from_millis(20), [15, 4]).unwrap();
        assert!((r[0] - 0.005).abs() < 1e-6, "{r:?}");
        assert!((r[1] - -0.004).abs() < 1e-6, "{r:?}");
        // A read before any take: no base.
        assert_eq!(b.rotation(50, t, [15, 4]), None);
        // No new input: no turn.
        assert_eq!(b.rotation(250, t, [10, 0]), None);
    }

    #[test]
    fn a_later_take_is_not_the_base_for_an_earlier_read() {
        let t = t0();
        let mut b = Book::default();
        b.take(100, t, [0, 0], S);
        b.take(300, t + Duration::from_millis(16), [20, 0], S); // N+2's take, after N+1's read at 150
        let r = b.rotation(150, t + Duration::from_millis(18), [25, 0]).unwrap();
        // Base is the take at 100: 25 counts (capped at 0.035 > 0.025, so not cut).
        assert!((r[0] - 0.025).abs() < 1e-6, "{r:?}");
    }

    #[test]
    fn dropped_counts_never_turn_a_slide() {
        let t = t0();
        let mut b = Book::default();
        b.take(100, t, [0, 0], S);
        // 8 counts arrive, then the title drops them (wheel open), then 3 more arrive.
        b.drop_since_last(120, t + Duration::from_millis(2), [8, 0]);
        let r = b.rotation(110, t + Duration::from_millis(3), [11, 0]).unwrap();
        assert!((r[0] - 0.003).abs() < 1e-6, "{r:?}");
        // Dropped again: nothing left.
        b.drop_since_last(130, t + Duration::from_millis(4), [11, 0]);
        assert_eq!(b.rotation(110, t + Duration::from_millis(5), [11, 0]), None);
    }

    #[test]
    fn the_newest_scale_is_used() {
        let t = t0();
        let mut b = Book::default();
        b.take(100, t, [0, 0], S);
        b.take(200, t + Duration::from_millis(16), [0, 0], [0.002, -0.002]); // aiming: a new scale
        let r = b.rotation(150, t + Duration::from_millis(17), [5, 0]).unwrap();
        assert!((r[0] - 0.010).abs() < 1e-6, "{r:?}");
    }

    #[test]
    fn a_flick_is_capped_and_counted() {
        let t = t0();
        let mut b = Book::default();
        b.take(100, t, [0, 0], S);
        let r = b.rotation(100, t, [1000, 1000]).unwrap();
        let len = r[0].hypot(r[1]);
        assert!((len - MAX_TURN_RAD).abs() < 1e-6, "{len}");
        assert!(r[0] > 0.0 && r[1] < 0.0, "direction kept: {r:?}");
        assert_eq!((b.stats.turns, b.stats.capped), (1, 1));
        b.rotation(100, t, [1, 0]).unwrap();
        assert_eq!((b.stats.turns, b.stats.capped), (2, 1));
    }

    #[test]
    fn late_slides_fade_to_the_real_camera() {
        let i = Some(Duration::from_millis(20));
        assert_eq!(fade(Duration::from_millis(0), i), 1.0);
        assert_eq!(fade(Duration::from_millis(40), i), 1.0);
        assert!((fade(Duration::from_millis(50), i) - 0.5).abs() < 1e-5);
        assert_eq!(fade(Duration::from_millis(60), i), 0.0);
        assert_eq!(fade(Duration::from_secs(1), i), 0.0);
        // No interval known yet: no fade.
        assert_eq!(fade(Duration::from_secs(1), None), 1.0);

        let t = t0();
        let mut b = Book::default();
        b.take(100, t, [0, 0], S);
        b.take(200, t + Duration::from_millis(20), [0, 0], S);
        assert_eq!(b.interval, Some(Duration::from_millis(20)));
        assert_eq!(b.rotation(200, t + Duration::from_millis(90), [5, 0]), None, "3.5 intervals past the base");
    }

    #[test]
    fn interval_ignores_pauses() {
        let t = t0();
        let mut b = Book::default();
        b.take(1, t, [0, 0], S);
        b.take(2, t + Duration::from_secs(2), [0, 0], S);
        assert_eq!(b.interval, None);
        b.take(3, t + Duration::from_millis(2010), [0, 0], S);
        assert_eq!(b.interval, Some(Duration::from_millis(10)));
        b.take(4, t + Duration::from_millis(2030), [0, 0], S);
        let ms = b.interval.unwrap().as_secs_f64() * 1000.0;
        assert!((ms - 11.0).abs() < 1e-3, "{ms}");
    }

    #[test]
    fn blend_eases_to_the_next_camera() {
        let r = [0.02, -0.01];
        assert_eq!(blend_to_next(r, 0.25), r);
        assert_eq!(blend_to_next(r, 0.5), r);
        assert_eq!(blend_to_next(r, 1.0), [0.0, -0.0]);
        assert_eq!(blend_to_next(r, 1.2), [0.0, -0.0]);
        assert_eq!(blend_to_next(r, f32::NAN), [0.0, -0.0]);
        let mid = blend_to_next(r, 0.75);
        assert!((mid[0] - 0.01).abs() < 1e-6, "{mid:?}");
    }

    #[test]
    fn snap_back_is_bounded_by_the_cap() {
        // Worst case: a capped turn at its full weight, a 90° view (scale 1) on 3840 px.
        let proj: [f32; 2] = [1.0, 16.0 / 9.0];
        let out: [f32; 2] = [3840.0, 2160.0];
        let bound = (MAX_TURN_RAD * 0.5 * (proj[0] * out[0]).max(proj[1] * out[1])).ceil() as u32;
        let t = t0();
        let mut b = Book::default();
        b.take(100, t, [0, 0], S);
        for counts in [[1, 0], [0, 1], [100_000, 0], [0, -100_000], [70_000, 70_000], [-3, 9_999]] {
            for a in [0.0, 0.3, 0.6, 0.9, 1.0] {
                let rot = blend_to_next(b.rotation(100, t, counts).unwrap(), a);
                let px = px_of(uv_offset(rot, proj), out);
                assert!(px <= bound, "{counts:?} a {a}: {px} px > {bound}");
            }
        }
        assert!(bound <= 68, "the cap stays a small step: {bound} px");
    }

    #[test]
    fn uv_offset_directions() {
        // Turn right: sample further right. Turn up: sample further up (smaller v).
        let o = uv_offset([0.01, 0.0], [1.0, 1.0]);
        assert!(o[0] > 0.0 && o[1] == 0.0, "{o:?}");
        let o = uv_offset([0.0, 0.01], [1.0, 1.0]);
        assert!(o[1] < 0.0 && o[0] == 0.0, "{o:?}");
        assert!((uv_offset([0.02, 0.0], [1.5, 1.0])[0] - 0.015).abs() < 1e-7);
        assert_eq!(uv_offset([f32::NAN, 0.0], [1.0, 1.0]), [0.0; 2]);
    }

    #[test]
    fn window_reports_snap_back_and_resets() {
        let t = t0();
        let mut s = Stats::default();
        assert_eq!(s.due(t), None, "the window starts");
        s.turn(false);
        s.turn(true);
        s.last_px = 12;
        s.took();
        s.took(); // no slide applied since: 0
        assert_eq!(s.due(t + Duration::from_secs(1)), None);
        s.unbound = 3;
        assert_eq!(s.due(t + Duration::from_secs(5)), Some((3, [2, 1, 12, 2])));
        assert_eq!(s.unbound, 0);
        assert_eq!((s.turns, s.capped, s.frames, s.snap.len()), (0, 0, 0, 0));
        assert_eq!(s.since, Some(t + Duration::from_secs(5)));
    }

    #[test]
    fn fragment_compiles_and_is_used() {
        use windows::core::s;
        const SOURCE: &str = concat!(
            include_str!("common.hlsl"),
            include_str!("inputcam.hlsl"),
            "[RootSignature(RS)] [numthreads(8, 8, 1)] void main(uint3 id : SV_DispatchThreadID) {\n",
            "  float2 uv = mv_input_rotate((float2(id.xy) + 0.5) / out_size);\n",
            "  MvOut[id.xy] = MvN.SampleLevel(MvLin, uv, 0);\n}\n",
        );
        let code = crate::host::compile(SOURCE, s!("main"), s!("cs_5_1")).expect("input camera fragment");
        assert!(!code.is_empty());
    }

    #[test]
    fn px_of_lengths() {
        assert_eq!(px_of([0.01, 0.0], [1000.0, 500.0]), 10);
        assert_eq!(px_of([0.003, 0.004], [1000.0, 1000.0]), 5);
        assert_eq!(px_of([f32::NAN, 0.0], [1.0, 1.0]), 0);
    }
    /// The slide toward `next` from the book (as `rotation_toward`, without the switches).
    fn toward(b: &mut Book, next: u64, at: Instant, counts: [i64; 2]) -> Option<[f32; 2]> {
        let base = b.base_for(next)?;
        b.rotation_from(base, at, counts)
    }

    #[test]
    fn a_frame_is_tied_to_the_take_before_its_first_read() {
        let t = t0();
        let mut b = Book::default();
        b.take(100, t, [0, 0], S); // N+1's take
        b.bind(7, 150); // N+1's first camera read
        b.take(200, t + Duration::from_millis(5), [10, 0], S); // a later take (the next frame's input)
        b.bind(7, 250); // N+1's camera read again (a second pass): the tie stays
        assert_eq!(b.base_for(7).map(|m| m.qpc), Some(100));
        // The slide toward N+1 turns by every count since N+1's take: the 10 taken later and 2 not taken yet.
        let r = toward(&mut b, 7, t + Duration::from_millis(6), [12, 0]).unwrap();
        assert!((r[0] - 0.012).abs() < 1e-6, "{r:?}");
    }

    #[test]
    fn the_slide_uses_its_own_next_frame_not_the_newest_read() {
        let t = t0();
        let mut b = Book::default();
        b.take(100, t, [0, 0], S);
        b.bind(7, 110);
        b.take(200, t + Duration::from_millis(16), [20, 0], S);
        b.bind(8, 210); // a newer frame's read
        // Toward frame 7: from its take (25 counts); toward 8: from its own (5 counts).
        let r7 = toward(&mut b, 7, t + Duration::from_millis(17), [25, 0]).unwrap();
        let r8 = toward(&mut b, 8, t + Duration::from_millis(17), [25, 0]).unwrap();
        assert!((r7[0] - 0.025).abs() < 1e-6, "{r7:?}");
        assert!((r8[0] - 0.005).abs() < 1e-6, "{r8:?}");
        // The newest tie is frame 8 (what `rotation_for` uses).
        assert_eq!(b.fed.back().map(|f| f.frame), Some(8));
    }

    #[test]
    fn no_take_before_the_read_leaves_the_frame_untied() {
        let t = t0();
        let mut b = Book::default();
        b.bind(3, 50); // no take at all
        assert!(b.fed.is_empty());
        b.take(100, t, [0, 0], S);
        b.bind(3, 90); // the frame's later read, after a take made after its first: still untied
        assert!(b.base_for(3).is_none());
        assert_eq!(toward(&mut b, 3, t, [5, 0]), None);
        b.bind(4, 100); // at the take's own time: tied
        assert_eq!(b.base_for(4).map(|m| m.qpc), Some(100));
    }

    #[test]
    fn an_older_frame_never_reties_and_old_ties_roll_off() {
        let t = t0();
        let mut b = Book::default();
        b.take(100, t, [0, 0], S);
        b.bind(10, 100);
        b.take(200, t, [1, 0], S);
        b.bind(9, 200); // older than the newest tie: left
        assert!(b.base_for(9).is_none());
        for f in 11..11 + FED as u64 {
            b.bind(f, 200);
        }
        assert_eq!(b.fed.len(), FED);
        assert!(b.base_for(10).is_none(), "rolled off");
        assert_eq!(b.base_for(10 + FED as u64).map(|m| m.qpc), Some(200));
    }

    #[test]
    fn drops_after_the_frames_take_are_left_out() {
        let t = t0();
        let mut b = Book::default();
        b.take(100, t, [0, 0], S);
        b.bind(5, 110);
        b.drop_since_last(120, t + Duration::from_millis(1), [6, 0]); // the wheel took 6 counts away
        let r = toward(&mut b, 5, t + Duration::from_millis(2), [9, 0]).unwrap();
        assert!((r[0] - 0.003).abs() < 1e-6, "{r:?}");
    }
}
