//! The camera-ahead pair (M0) and N+1's camera for slide 1 (M2) (interfaces §1.6, L06).
//!
//! Cameras come from `crate::fgcamera`'s velocity-pass read ([`read_at`], its hook). A read belongs to the
//! frame after the last one presented: reads after N's present (the dlssfg hook, [`at_present`]) are N+1's.
//! Per frame this keeps its first read time (when its camera first reached the CPU) and its last camera.
//!
//! The camera-ahead measure (M0, `CMAC_AMD_MUDVISION_CAMLEAD`): lead = card_end(N) − read(N+1), where
//! card_end(N) is N's `End` stamp (fed by the stamps lane through [`card_end`], in the ticks of the host queue
//! it was written on) moved onto the processor's clock with that queue's clock calibration. A positive lead
//! means N+1's camera was on the CPU before the card had finished N: a slide of N can use N+1's camera.
//! Every 5 s: event 1005 (lead_p5_us + 2^31, lead_p50_us + 2^31, negative_frames, frames).
//!
//! The calibration: `crate::host::Host::queue_clock` reads the queue's clock; it is bracketed by two
//! processor-clock reads and the pair is taken at their midpoint (refused when the call took over
//! [`CALIBRATION_MOST_US`]), refreshed at most once a second per queue. (`cardpace`'s `clocks()` is private;
//! this is the same pairing with no edit there.)
//!
//! Everything here runs only while `on()` or `config().camlead`; off, the hook in `fgcamera` is not reached and
//! every function returns at once with nothing kept.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::events;
use super::frame::FrameId;
use crate::fgcamera::Camera;

/// Frames kept.
const KEPT: usize = 8;
/// How often 1005 is emitted.
const WINDOW: Duration = Duration::from_secs(5);
/// Samples kept per window at most (a 5 s window at a few hundred fps).
const WINDOW_MOST: usize = 4096;
/// A queue's calibration is refreshed at most this often.
const RECALIBRATE: Duration = Duration::from_secs(1);
/// A calibration whose bracketing processor reads are further apart than this is refused.
pub(crate) const CALIBRATION_MOST_US: i64 = 200;
/// The signed offset of 1005's lead fields.
pub(crate) const LEAD_OFFSET: i64 = 1 << 31;
/// Slide 1 in camera mode: N+1's projection must be N's (the scales, relative) to this much.
const SAME_PROJECTION: f32 = 1e-3;
/// A projection offset is a jitter when it moves the picture by at most this many pixels.
const MOST_JITTER_PX: f32 = 1.0;

/// The processor's clock now (QPC ticks).
pub(crate) fn qpc_now() -> i64 {
    let mut ticks = 0;
    // SAFETY: a plain query into a local.
    unsafe { windows_sys::Win32::System::Performance::QueryPerformanceCounter(&mut ticks) };
    ticks
}

/// The processor clock's ticks a second.
fn qpc_hz() -> i64 {
    static HZ: std::sync::OnceLock<i64> = std::sync::OnceLock::new();
    *HZ.get_or_init(|| {
        let mut hz = 0;
        // SAFETY: a plain query into a local.
        unsafe { windows_sys::Win32::System::Performance::QueryPerformanceFrequency(&mut hz) };
        hz.max(1)
    })
}

/// A queue's clock paired with the processor's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Calibration {
    pub card: u64,
    pub qpc: i64,
    pub card_hz: u64,
    pub qpc_hz: i64,
}

impl Calibration {
    /// The pair from a card read `card` taken between processor reads `before` and `after`: the midpoint,
    /// or none when the read took over [`CALIBRATION_MOST_US`] or a rate is zero. Pure.
    pub(crate) fn bracketed(card: u64, card_hz: u64, before: i64, after: i64, qpc_hz: i64) -> Option<Self> {
        if card_hz == 0 || qpc_hz <= 0 || after < before {
            return None;
        }
        let took_us = i128::from(after - before) * 1_000_000 / i128::from(qpc_hz);
        (took_us <= i128::from(CALIBRATION_MOST_US)).then_some(Self { card, qpc: before + (after - before) / 2, card_hz, qpc_hz })
    }

    /// Card time `ticks` on the processor's clock. Pure.
    pub(crate) fn qpc_of(&self, ticks: u64) -> i64 {
        let d = i128::from(ticks) - i128::from(self.card);
        (i128::from(self.qpc) + d * i128::from(self.qpc_hz) / i128::from(self.card_hz)) as i64
    }
}

/// lead = end − read, in µs (signed). Pure.
pub(crate) fn lead_us(end_qpc: i64, read_qpc: i64, qpc_hz: i64) -> i64 {
    (i128::from(end_qpc - read_qpc) * 1_000_000 / i128::from(qpc_hz.max(1))) as i64
}

/// A signed µs value in a 1005 field: + 2^31, clamped to u32. Pure.
pub(crate) fn offset_field(us: i64) -> u32 {
    (us + LEAD_OFFSET).clamp(0, i64::from(u32::MAX)) as u32
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// The jump from camera `a` to `b`: the distance moved (metres) and the angle turned (degrees, of the
/// rotation that takes `a`'s axes onto `b`'s: acos((trace − 1) / 2)). Pure.
pub(crate) fn jump_between(a: &Camera, b: &Camera) -> (f32, f32) {
    let d: [f32; 3] = std::array::from_fn(|i| b.position[i] - a.position[i]);
    let metres = dot(d, d).sqrt();
    let trace = dot(a.right, b.right) + dot(a.up, b.up) + dot(a.back, b.back);
    let degrees = ((trace - 1.0) * 0.5).clamp(-1.0, 1.0).acos().to_degrees();
    (metres, degrees)
}

/// Whether `next` (N+1's camera) can stand in for N's in slide 1: the same render size, the same projection
/// scales, and both offsets only a jitter (at most [`MOST_JITTER_PX`]). Pure.
pub(crate) fn fits_slide(n: &Camera, next: &Camera) -> bool {
    let jitter = |c: &Camera| c.jitter_pixels().iter().all(|p| p.is_finite() && p.abs() <= MOST_JITTER_PX);
    (0..2).all(|i| {
        (n.viewport[i] - next.viewport[i]).abs() < 0.5
            && (n.scale[i] - next.scale[i]).abs() <= SAME_PROJECTION * n.scale[i].abs().max(1e-6)
    }) && jitter(n)
        && jitter(next)
}

/// What is kept of one frame.
#[derive(Clone, Copy, Debug, Default)]
struct Slot {
    id: u64,
    /// When the frame's camera first reached the CPU.
    first_read: Option<i64>,
    /// When it was last read, and that camera.
    last_read: Option<i64>,
    camera: Option<Camera>,
    /// The frame's `End` stamp: the host queue and its ticks.
    end: Option<(usize, u64)>,
    /// Its lead was counted.
    counted: bool,
}

/// The lead window.
#[derive(Debug)]
struct Window {
    started: Option<Instant>,
    leads: Vec<u32>,
    negative: u64,
    frames: u64,
}

impl Window {
    const fn new() -> Self {
        Self { started: None, leads: Vec::new(), negative: 0, frames: 0 }
    }

    fn add(&mut self, lead_us: i64) {
        if self.leads.len() < WINDOW_MOST {
            self.leads.push(offset_field(lead_us));
        }
        self.negative += u64::from(lead_us < 0);
        self.frames += 1;
    }

    /// 1005's fields once [`WINDOW`] has passed since the window started (then it starts again); none
    /// before, or with no frame in it.
    fn due(&mut self, now: Instant) -> Option<[u64; 4]> {
        let started = *self.started.get_or_insert(now);
        if now.duration_since(started) < WINDOW {
            return None;
        }
        self.started = Some(now);
        let frames = std::mem::take(&mut self.frames);
        let negative = std::mem::take(&mut self.negative);
        let mut leads = std::mem::take(&mut self.leads);
        if frames == 0 {
            return None;
        }
        let [p5, p50, ..] = events::percentiles(&mut leads);
        Some([u64::from(p5), u64::from(p50), negative, frames])
    }
}

/// The frames' cameras and the lead window.
#[derive(Debug)]
struct State {
    /// The frame reads now belong to (the last presented + 1); none before the first present.
    open: Option<u64>,
    slots: [Slot; KEPT],
    calibration: [Option<(Calibration, Instant)>; 2],
    window: Window,
}

impl State {
    const fn new() -> Self {
        const EMPTY: Slot = Slot { id: 0, first_read: None, last_read: None, camera: None, end: None, counted: false };
        Self { open: None, slots: [EMPTY; KEPT], calibration: [None, None], window: Window::new() }
    }

    fn slot(&self, id: u64) -> Option<&Slot> {
        let s = &self.slots[(id % KEPT as u64) as usize];
        (s.id == id).then_some(s)
    }

    /// The slot of `id`, emptied when it held another frame.
    fn slot_mut(&mut self, id: u64) -> &mut Slot {
        let s = &mut self.slots[(id % KEPT as u64) as usize];
        if s.id != id {
            *s = Slot { id, ..Slot::default() };
        }
        s
    }

    /// A read of the open frame; returns that frame (none before the first present: the read is not kept).
    fn read(&mut self, qpc: i64, camera: &Camera) -> Option<u64> {
        let open = self.open?;
        let s = self.slot_mut(open);
        s.first_read.get_or_insert(qpc);
        s.last_read = Some(qpc);
        s.camera = Some(*camera);
        Some(open)
    }

    /// N presented: later reads are N+1's. An id at or before the last one (a reset) forgets every frame.
    fn presented(&mut self, n: u64) {
        if self.open.is_some_and(|open| n < open.saturating_sub(1)) {
            let window = std::mem::replace(&mut self.window, Window::new());
            *self = Self::new();
            self.window = window;
        }
        self.open = Some(n + 1);
        self.slot_mut(n + 1);
    }

    fn end(&mut self, n: u64, queue: usize, ticks: u64) {
        if self.slot(n).is_some() || self.open.is_some_and(|open| n + 1 >= open && n <= open) {
            self.slot_mut(n).end = Some((queue, ticks));
        }
    }

    /// Every frame N whose `End` and N+1's first read are both known, and whose queue is calibrated,
    /// counted once: its lead (µs).
    fn leads(&mut self) -> Vec<i64> {
        let mut out = Vec::new();
        for i in 0..KEPT {
            let s = self.slots[i];
            let (Some((queue, ticks)), false) = (s.end, s.counted) else { continue };
            let Some(read) = self.slot(s.id + 1).and_then(|next| next.first_read) else { continue };
            let Some((cal, _)) = self.calibration.get(queue).copied().flatten() else { continue };
            out.push(lead_us(cal.qpc_of(ticks), read, cal.qpc_hz));
            self.slots[i].counted = true;
        }
        out
    }

    fn next_camera(&self, n: u64) -> Option<Camera> {
        let (this, next) = (self.slot(n)?, self.slot(n + 1)?);
        let (cam, next_cam) = (this.camera?, next.camera?);
        (next.first_read? > this.last_read? && fits_slide(&cam, &next_cam)).then_some(next_cam)
    }

    fn jump(&self, n: u64) -> Option<(f32, f32)> {
        Some(jump_between(&self.slot(n)?.camera?, &self.slot(n + 1)?.camera?))
    }
}

static STATE: Mutex<State> = Mutex::new(State::new());

fn state() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether anything here runs: the master, or the M0 camera-ahead measure.
fn active() -> bool {
    super::on() || super::config().camlead
}

/// N+1's camera reached the CPU (`fgcamera`'s hook, with the processor's clock at the read).
pub(crate) fn read_at(qpc: i64, camera: &Camera) {
    if active() {
        let frame = state().read(qpc, camera);
        // (M4: the frame the read belongs to is tied to the title's take at or before its first read.)
        if let Some(frame) = frame {
            super::inputcam::camera_read(FrameId(frame), qpc);
        }
    }
}

/// N's `End` stamp, in the ticks of host queue `queue` (`crate::queues::GRAPHICS` for the title's lists): fed
/// by the stamps lane (L03) when it resolves N's marks. Nothing when off.
pub(crate) fn card_end(n: FrameId, queue: usize, ticks: u64) {
    if active() && queue < 2 {
        state().end(n.0, queue, ticks);
    }
}

/// The calibration of host queue `queue` now, or none (the queue's clock could not be read, or the read
/// took too long).
pub(crate) fn calibrate(host: &crate::host::Host, queue: usize) -> Option<Calibration> {
    let before = qpc_now();
    let (card, card_hz) = host.queue_clock(queue)?;
    let after = qpc_now();
    Calibration::bracketed(card, card_hz, before, after, qpc_hz())
}

/// At N's present: later reads are N+1's; the leads whose two ends are known join the window (1005 every
/// 5 s); N's camera and read time go into its frame record.
pub(crate) fn at_present(host: &crate::host::Host, n: FrameId) {
    if !active() {
        return;
    }
    let now = Instant::now();
    let (fields, mine) = {
        let mut st = state();
        st.presented(n.0);
        let wanted: Vec<usize> = st.slots.iter().filter_map(|s| s.end.filter(|_| !s.counted).map(|(q, _)| q)).collect();
        for queue in wanted {
            let stale = st.calibration[queue].is_none_or(|(_, at)| now.duration_since(at) >= RECALIBRATE);
            if stale && let Some(cal) = calibrate(host, queue) {
                st.calibration[queue] = Some((cal, now));
            }
        }
        for lead in st.leads() {
            st.window.add(lead);
        }
        let mine = st.slot(n.0).map(|s| (s.camera, s.first_read));
        (st.window.due(now), mine)
    };
    if let Some(p) = fields {
        events::emit(events::CAMERA_AHEAD, 0, p);
    }
    if let Some((camera, read)) = mine
        && let Some(f) = super::frame::ring().get_mut(n)
    {
        f.camera = camera;
        f.camera_read_qpc = read;
    }
}

/// M2 slide 1 in camera mode: N+1's camera if it was first read after N's last read, and fits N (the same
/// render size and projection; both offsets only a jitter). Returned as read (its own jitter).
pub(crate) fn next_camera(n: FrameId) -> Option<Camera> {
    if !super::on() {
        return None;
    }
    state().next_camera(n.0)
}

/// The camera jump between N and N+1 (metres, degrees), for gates.rs. N+1's camera is its latest read.
pub(crate) fn jump(n: FrameId) -> Option<(f32, f32)> {
    if !super::on() {
        return None;
    }
    state().jump(n.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cam(position: [f32; 3]) -> Camera {
        Camera {
            position,
            right: [1.0, 0.0, 0.0],
            up: [0.0, 1.0, 0.0],
            back: [0.0, 0.0, 1.0],
            scale: [1.0, 16.0 / 9.0],
            offset: [0.5 / 1920.0, -0.25 / 1080.0],
            depth: [0.0, 0.1],
            viewport: [1920.0, 1080.0],
        }
    }

    /// A camera turned `deg` about the up axis.
    fn turned(deg: f32) -> Camera {
        let (s, c) = deg.to_radians().sin_cos();
        Camera { right: [c, 0.0, -s], back: [s, 0.0, c], ..cam([0.0; 3]) }
    }

    const HZ: i64 = 10_000_000;

    #[test]
    fn calibration_takes_the_midpoint_and_refuses_a_slow_read() {
        let c = Calibration::bracketed(1_000, 100_000_000, 5_000, 5_100, HZ).expect("10 µs read");
        assert_eq!(c.qpc, 5_050);
        // 300 µs between the two reads: refused.
        assert!(Calibration::bracketed(1_000, 100_000_000, 5_000, 8_000, HZ).is_none());
        // Exactly the limit: kept.
        assert!(Calibration::bracketed(1_000, 100_000_000, 0, 2_000, HZ).is_some());
        assert!(Calibration::bracketed(1_000, 0, 0, 10, HZ).is_none());
        assert!(Calibration::bracketed(1_000, 1, 10, 0, HZ).is_none(), "backwards");
    }

    #[test]
    fn calibration_moves_card_ticks_onto_the_processor_clock() {
        // Card 100 MHz, processor 10 MHz: 1 ms of card = 100_000 ticks = 10_000 processor ticks.
        let c = Calibration { card: 1_000_000, qpc: 50_000, card_hz: 100_000_000, qpc_hz: HZ };
        assert_eq!(c.qpc_of(1_000_000), 50_000);
        assert_eq!(c.qpc_of(1_100_000), 60_000);
        assert_eq!(c.qpc_of(900_000), 40_000, "before the pair");
        // Large tick counts do not overflow.
        let c = Calibration { card: u64::MAX / 2, qpc: i64::MAX / 4, card_hz: 1_000_000_000, qpc_hz: HZ };
        assert_eq!(c.qpc_of(u64::MAX / 2 + 1_000_000_000), i64::MAX / 4 + HZ);
    }

    #[test]
    fn lead_sign_ahead_is_positive() {
        // N's card end 2 ms after N+1's read: the camera was ahead by 2 ms.
        assert_eq!(lead_us(30_000, 10_000, HZ), 2_000);
        // Read after the card finished: negative.
        assert_eq!(lead_us(10_000, 15_000, HZ), -500);
        assert_eq!(offset_field(0), 1 << 31);
        assert_eq!(offset_field(-500), (1u32 << 31) - 500);
        assert_eq!(offset_field(2_000), (1u32 << 31) + 2_000);
        assert_eq!(offset_field(i64::MIN / 2), 0, "clamped");
    }

    #[test]
    fn a_read_names_the_frame_it_belongs_to() {
        // (M4 ties that frame to the take that fed it.)
        let mut st = State::new();
        assert_eq!(st.read(1, &cam([0.0; 3])), None, "before any present");
        st.presented(9);
        assert_eq!(st.read(2, &cam([0.0; 3])), Some(10));
        assert_eq!(st.read(3, &cam([0.0; 3])), Some(10), "a second read of the same frame");
        st.presented(10);
        assert_eq!(st.read(4, &cam([0.0; 3])), Some(11));
    }

    #[test]
    fn lead_pairs_n_end_with_n1_first_read() {
        let mut st = State::new();
        st.read(1, &cam([0.0; 3])); // before any present: dropped
        assert!(st.slots.iter().all(|s| s.camera.is_none()));
        st.presented(9); // reads now N = 10's
        st.read(100, &cam([0.0; 3]));
        st.presented(10); // reads now N+1 = 11's
        st.read(5_000, &cam([1.0, 0.0, 0.0]));
        st.read(6_000, &cam([1.5, 0.0, 0.0]));
        // N's End: card tick 1_070_000 → qpc 57_000 with this pair.
        st.calibration[0] = Some((Calibration { card: 1_000_000, qpc: 50_000, card_hz: 100_000_000, qpc_hz: HZ }, Instant::now()));
        st.end(10, 0, 1_070_000);
        // End at 57_000, first read 5_000: (52_000 ticks) = 5_200 µs.
        assert_eq!(st.leads(), vec![5_200]);
        assert!(st.leads().is_empty(), "counted once");
        // An End on an uncalibrated queue waits.
        st.presented(11);
        st.read(70_000, &cam([2.0, 0.0, 0.0]));
        st.end(11, 1, 1_000);
        assert!(st.leads().is_empty());
        st.calibration[1] = Some((Calibration { card: 0, qpc: 80_000, card_hz: 10_000_000, qpc_hz: HZ }, Instant::now()));
        assert_eq!(st.leads(), vec![(81_000 - 70_000) / 10]);
    }

    #[test]
    fn a_reset_forgets_the_frames() {
        let mut st = State::new();
        st.presented(40);
        st.read(10, &cam([0.0; 3]));
        st.presented(41);
        st.read(20, &cam([1.0, 0.0, 0.0]));
        assert!(st.jump(41).is_some() || st.slot(41).is_some());
        // The ring restarted at 3.
        st.presented(3);
        assert!(st.slot(41).is_none() && st.slot(42).is_none());
        assert_eq!(st.open, Some(4));
    }

    #[test]
    fn window_emits_after_five_seconds() {
        let mut w = Window::new();
        let t = Instant::now();
        assert!(w.due(t).is_none(), "starts");
        for lead in [-300, 1_000, 2_000, 3_000] {
            w.add(lead);
        }
        assert!(w.due(t + Duration::from_secs(4)).is_none());
        let p = w.due(t + Duration::from_secs(5)).expect("due");
        // n = 4: p5 = 1st, p50 = 2nd.
        assert_eq!(p, [u64::from(offset_field(-300)), u64::from(offset_field(1_000)), 1, 4]);
        assert!(w.due(t + Duration::from_secs(11)).is_none(), "empty window: nothing");
    }

    #[test]
    fn jump_distance_and_turn() {
        let (m, d) = jump_between(&cam([0.0; 3]), &cam([3.0, 4.0, 0.0]));
        assert!((m - 5.0).abs() < 1e-5 && d.abs() < 1e-2, "{m} {d}");
        let (m, d) = jump_between(&cam([0.0; 3]), &turned(30.0));
        assert!(m.abs() < 1e-6 && (d - 30.0).abs() < 1e-2, "{d}");
        let (_, d) = jump_between(&cam([0.0; 3]), &turned(180.0));
        assert!((d - 180.0).abs() < 0.1, "{d}");
    }

    #[test]
    fn jump_and_next_camera_from_the_state() {
        let mut st = State::new();
        st.presented(9);
        st.read(100, &cam([0.0; 3]));
        st.presented(10);
        assert!(st.jump(10).is_none(), "no N+1 camera yet");
        st.read(200, &cam([0.0, 0.0, -2.0]));
        let (m, _) = st.jump(10).expect("both");
        assert!((m - 2.0).abs() < 1e-6);
        assert_eq!(st.next_camera(10), Some(cam([0.0, 0.0, -2.0])));
        assert!(st.next_camera(11).is_none());
    }

    #[test]
    fn next_camera_needs_a_later_read_and_the_same_projection() {
        let mut st = State::new();
        st.presented(9);
        st.read(500, &cam([0.0; 3]));
        st.presented(10);
        st.read(400, &cam([1.0, 0.0, 0.0])); // read before N's last read (clock order broken)
        assert!(st.next_camera(10).is_none());

        let n = cam([0.0; 3]);
        assert!(fits_slide(&n, &cam([1.0, 0.0, 0.0])));
        assert!(!fits_slide(&n, &Camera { viewport: [2560.0, 1440.0], ..n }), "another size");
        assert!(!fits_slide(&n, &Camera { scale: [1.2, 16.0 / 9.0], ..n }), "another field of view");
        assert!(!fits_slide(&n, &Camera { offset: [4.0 / 1920.0, 0.0], ..n }), "not a jitter");
        assert!(fits_slide(&n, &Camera { offset: [-0.4 / 1920.0, 0.3 / 1080.0], ..n }), "another jitter");
    }

    #[test]
    fn everything_inert_when_off() {
        // The skeleton's switches are all off (and so on any non-AMD card): nothing is kept or given.
        if super::super::on() || super::super::config().camlead {
            return;
        }
        read_at(1, &cam([0.0; 3]));
        card_end(FrameId(1), 0, 5);
        assert!(state().open.is_none());
        assert!(next_camera(FrameId(1)).is_none());
        assert!(jump(FrameId(1)).is_none());
    }
}
