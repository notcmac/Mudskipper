//! `slides_allowed` (interfaces §1.12, L17): whether slides may be shown for the pair N → N+1, and the
//! per-gate counts of event 1016 (`mudvision_gates`). Only consulted under `on()`; with every switch off
//! nothing here runs and [`count`] returns at once.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::Config;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Gate {
    Open = 0,
    CameraCut = 1,
    CameraJump = 2,
    NoVelocityPass = 3,
    Paused = 4,
    FastReal = 5,
    Remaking = 6,
    Unfocused = 7,
    MemoryOff = 8,
    NoPicture = 9,
}

/// Every gate, by its `repr` (the count slots of [`Window`]).
const GATES: usize = 10;

pub(crate) struct GateInputs {
    /// GDFG's `cuts` verdict for N ([`cut_of`]).
    pub cut_pass_says_cut: bool,
    /// The camera jump between N and N+1 (metres, degrees), `camera::jump`; `None`: not known (no gate).
    pub jump: Option<(f32, f32)>,
    /// The velocity pass ran this frame (none in menus, the map, loading).
    pub velocity_seen: bool,
    /// The title's sim step (`simstep`); `Some(0)`: paused; `None`: not known (no gate).
    pub sim_step_us: Option<u32>,
    /// The real frame interval (N → N+1, or its average).
    pub real_interval: Duration,
    /// The display's refresh rate (Hz).
    pub refresh: f32,
    /// The swap chain is being remade (`PresentQueue::idle`).
    pub remaking: bool,
    /// The window is focused and visible.
    pub focused: bool,
    /// `memory::allowed()`.
    pub memory_ok: bool,
    /// N's picture (and the slide's sources) exist.
    pub picture: bool,
}

/// The camera turn between N and N+1 past which the pair gets no slides (degrees) [design]: a warp of N's
/// picture across a turn this large reveals more than it shows.
pub(crate) const JUMP_DEGREES: f32 = 30.0;

/// The metre threshold when `CMAC_AMD_MUDVISION_JUMP` is not a positive finite number (its default).
const JUMP_M_DEFAULT: f32 = 8.0;

/// Slides need a real interval of at least this many refresh periods (PLAN M1 gates).
const MIN_PERIODS: f64 = 2.0;

/// Pure, tested. The first gate that holds, in this order: the system states (`NoPicture`, `Remaking`,
/// `Unfocused`, `MemoryOff`), then the content (`NoVelocityPass`, `Paused`, `CameraCut`, `CameraJump`), then
/// the timing (`FastReal`); `Open` when none holds. Unknown inputs never open a gate that a known one would
/// close: an unknown refresh closes `FastReal`; a NaN jump closes `CameraJump`; an unknown jump or sim step
/// leaves its gate to the others (the `cuts` pass still covers cuts).
pub(crate) fn slides_allowed(g: &GateInputs, cfg: &Config) -> Gate {
    if !g.picture {
        return Gate::NoPicture;
    }
    if g.remaking {
        return Gate::Remaking;
    }
    if !g.focused {
        return Gate::Unfocused;
    }
    if !g.memory_ok {
        return Gate::MemoryOff;
    }
    if !g.velocity_seen {
        return Gate::NoVelocityPass;
    }
    if g.sim_step_us == Some(0) {
        return Gate::Paused;
    }
    if g.cut_pass_says_cut {
        return Gate::CameraCut;
    }
    if let Some((metres, degrees)) = g.jump
        && jumped(metres, degrees, cfg.jump_m)
    {
        return Gate::CameraJump;
    }
    if too_fast(g.real_interval, g.refresh) {
        return Gate::FastReal;
    }
    Gate::Open
}

/// The jump is past the thresholds (or not a number).
fn jumped(metres: f32, degrees: f32, jump_m: f32) -> bool {
    let limit_m = if jump_m.is_finite() && jump_m > 0.0 {
        jump_m
    } else {
        JUMP_M_DEFAULT
    };
    !(metres.abs() <= limit_m) || !(degrees.abs() <= JUMP_DEGREES)
}

/// The real interval is under [`MIN_PERIODS`] refresh periods; an unknown refresh counts as too fast.
fn too_fast(real: Duration, refresh: f32) -> bool {
    if !(refresh.is_finite() && refresh > 0.0) {
        return true;
    }
    real.as_secs_f64() * f64::from(refresh) < MIN_PERIODS
}

/// GDFG's `cuts` verdict for prepare pass `game` (`gdfg::last_cut`); not known reads as no cut.
pub(crate) fn cut_of(game: u64) -> bool {
    crate::gdfg::last_cut(game).unwrap_or(false)
}

/// One 5 s window of gate verdicts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Window {
    /// Frames per gate, by `Gate as u8` (slot 0: open).
    counts: [u64; GATES],
    frames: u64,
}

impl Window {
    fn add(&mut self, g: Gate) {
        self.counts[g as usize] += 1;
        self.frames += 1;
    }

    /// Event 1016's words: pack_u16x4(cut, jump, no_velocity, paused), pack_u16x4(fast_real, remaking,
    /// unfocused, memory), no_picture, frames.
    fn payload(&self) -> [u64; 4] {
        use mudskipper_blackbox::payload::pack_u16x4;
        let c = &self.counts;
        [
            pack_u16x4(c[1], c[2], c[3], c[4]),
            pack_u16x4(c[5], c[6], c[7], c[8]),
            c[9],
            self.frames,
        ]
    }

    /// Frames gated (any gate but `Open`).
    fn gated(&self) -> u64 {
        self.frames - self.counts[Gate::Open as usize]
    }
}

/// How often 1016 is sent.
const EVERY: Duration = Duration::from_secs(5);

/// The current window and when it began.
static WINDOW: Mutex<(Window, Option<Instant>)> = Mutex::new((
    Window {
        counts: [0; GATES],
        frames: 0,
    },
    None,
));

/// Counts per gate; 1016 every 5 s (pack_u16x4 of the counts in two words + frames). Nothing unless `on()`.
pub(crate) fn count(g: Gate) {
    if !super::on() {
        return;
    }
    let now = Instant::now();
    let done = {
        let mut w = WINDOW.lock().unwrap_or_else(|e| e.into_inner());
        w.0.add(g);
        let began = *w.1.get_or_insert(now);
        if now.duration_since(began) >= EVERY {
            Some(std::mem::replace(&mut *w, (Window::default(), Some(now))).0)
        } else {
            None
        }
    };
    if let Some(w) = done {
        super::events::emit(super::events::GATES, 0, w.payload());
        tracing::debug!(
            "mud-vision gates: {} of {} frames gated (cut/jump/no velocity/paused/fast real/remaking/unfocused/\
             memory/no picture {:?})",
            w.gated(),
            w.frames,
            &w.counts[1..],
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> Config {
        // The skeleton's config is every switch off with the defaults (jump 8 m); the gates do not read the
        // master.
        *super::super::switches::config()
    }

    /// Every input open: 60 Hz refresh, 30 fps real (2 periods).
    fn open() -> GateInputs {
        GateInputs {
            cut_pass_says_cut: false,
            jump: Some((0.5, 2.0)),
            velocity_seen: true,
            sim_step_us: Some(16_667),
            real_interval: Duration::from_micros(33_334),
            refresh: 60.0,
            remaking: false,
            focused: true,
            memory_ok: true,
            picture: true,
        }
    }

    fn with(f: impl FnOnce(&mut GateInputs)) -> Gate {
        let mut g = open();
        f(&mut g);
        slides_allowed(&g, &cfg())
    }

    #[test]
    fn all_open() {
        assert_eq!(slides_allowed(&open(), &cfg()), Gate::Open);
    }

    #[test]
    fn each_gate_alone() {
        assert_eq!(with(|g| g.cut_pass_says_cut = true), Gate::CameraCut);
        assert_eq!(with(|g| g.jump = Some((9.0, 0.0))), Gate::CameraJump);
        assert_eq!(with(|g| g.jump = Some((-9.0, 0.0))), Gate::CameraJump);
        assert_eq!(with(|g| g.jump = Some((0.0, 31.0))), Gate::CameraJump);
        assert_eq!(with(|g| g.velocity_seen = false), Gate::NoVelocityPass);
        assert_eq!(with(|g| g.sim_step_us = Some(0)), Gate::Paused);
        assert_eq!(
            with(|g| g.real_interval = Duration::from_micros(30_000)),
            Gate::FastReal
        );
        assert_eq!(with(|g| g.remaking = true), Gate::Remaking);
        assert_eq!(with(|g| g.focused = false), Gate::Unfocused);
        assert_eq!(with(|g| g.memory_ok = false), Gate::MemoryOff);
        assert_eq!(with(|g| g.picture = false), Gate::NoPicture);
    }

    #[test]
    fn jump_edges() {
        assert_eq!(
            with(|g| g.jump = Some((8.0, 30.0))),
            Gate::Open,
            "at the thresholds: open"
        );
        assert_eq!(with(|g| g.jump = Some((8.01, 0.0))), Gate::CameraJump);
        assert_eq!(
            with(|g| g.jump = None),
            Gate::Open,
            "unknown jump: left to the cuts pass"
        );
        assert_eq!(with(|g| g.jump = Some((f32::NAN, 0.0))), Gate::CameraJump);
        assert_eq!(
            with(|g| g.jump = Some((0.0, f32::INFINITY))),
            Gate::CameraJump
        );
    }

    #[test]
    fn jump_threshold_from_config() {
        let mut c = cfg();
        let g = GateInputs {
            jump: Some((5.0, 0.0)),
            ..open()
        };
        c.jump_m = 4.0;
        assert_eq!(slides_allowed(&g, &c), Gate::CameraJump);
        c.jump_m = 6.0;
        assert_eq!(slides_allowed(&g, &c), Gate::Open);
        // Not a positive finite number: the default 8 m.
        for bad in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            c.jump_m = bad;
            assert_eq!(slides_allowed(&g, &c), Gate::Open, "{bad}");
            assert_eq!(
                slides_allowed(
                    &GateInputs {
                        jump: Some((8.5, 0.0)),
                        ..open()
                    },
                    &c
                ),
                Gate::CameraJump
            );
        }
    }

    #[test]
    fn fast_real_edges() {
        // 144 Hz: 2 periods = 13.89 ms.
        let at = |us: u64, hz: f32| {
            with(|g| {
                g.real_interval = Duration::from_micros(us);
                g.refresh = hz;
            })
        };
        assert_eq!(at(13_800, 144.0), Gate::FastReal);
        assert_eq!(at(13_900, 144.0), Gate::Open);
        // 244 Hz, 51 fps: open.
        assert_eq!(at(19_600, 244.0), Gate::Open);
        // 60 Hz, 51 fps: under 2 periods.
        assert_eq!(at(19_600, 60.0), Gate::FastReal);
        // Unknown refresh or interval: no slides.
        assert_eq!(at(33_000, 0.0), Gate::FastReal);
        assert_eq!(at(33_000, f32::NAN), Gate::FastReal);
        assert_eq!(at(0, 60.0), Gate::FastReal);
    }

    #[test]
    fn unknown_sim_step_is_not_pause() {
        assert_eq!(with(|g| g.sim_step_us = None), Gate::Open);
    }

    #[test]
    fn order_system_then_content_then_timing() {
        let mut g = GateInputs {
            cut_pass_says_cut: true,
            jump: Some((100.0, 90.0)),
            velocity_seen: false,
            sim_step_us: Some(0),
            real_interval: Duration::ZERO,
            refresh: 60.0,
            remaking: true,
            focused: false,
            memory_ok: false,
            picture: false,
        };
        let order = [
            Gate::NoPicture,
            Gate::Remaking,
            Gate::Unfocused,
            Gate::MemoryOff,
            Gate::NoVelocityPass,
            Gate::Paused,
            Gate::CameraCut,
            Gate::CameraJump,
            Gate::FastReal,
        ];
        for want in order {
            assert_eq!(slides_allowed(&g, &cfg()), want);
            match want {
                Gate::NoPicture => g.picture = true,
                Gate::Remaking => g.remaking = false,
                Gate::Unfocused => g.focused = true,
                Gate::MemoryOff => g.memory_ok = true,
                Gate::NoVelocityPass => g.velocity_seen = true,
                Gate::Paused => g.sim_step_us = Some(16_000),
                Gate::CameraCut => g.cut_pass_says_cut = false,
                Gate::CameraJump => g.jump = None,
                Gate::FastReal => g.real_interval = Duration::from_millis(40),
                Gate::Open => unreachable!(),
            }
        }
        assert_eq!(slides_allowed(&g, &cfg()), Gate::Open);
    }

    #[test]
    fn window_payload_layout() {
        let mut w = Window::default();
        let all = [
            Gate::Open,
            Gate::CameraCut,
            Gate::CameraJump,
            Gate::NoVelocityPass,
            Gate::Paused,
            Gate::FastReal,
            Gate::Remaking,
            Gate::Unfocused,
            Gate::MemoryOff,
            Gate::NoPicture,
        ];
        for (i, &g) in all.iter().enumerate() {
            for _ in 0..=i {
                w.add(g);
            }
        }
        let p = w.payload();
        use mudskipper_blackbox::payload::unpack_u16x4;
        assert_eq!(unpack_u16x4(p[0]), [2, 3, 4, 5]);
        assert_eq!(unpack_u16x4(p[1]), [6, 7, 8, 9]);
        assert_eq!(p[2], 10);
        assert_eq!(p[3], 55);
        assert_eq!(w.gated(), 54);
    }

    #[test]
    fn window_payload_saturates() {
        let mut w = Window::default();
        w.counts[Gate::CameraCut as usize] = 70_000;
        w.frames = 70_000;
        assert_eq!(
            mudskipper_blackbox::payload::unpack_u16x4(w.payload()[0])[0],
            0xFFFF
        );
    }

    #[test]
    fn count_is_inert_when_off() {
        // `on()` is false (no AMD card, no master): nothing is counted or emitted.
        count(Gate::CameraCut);
        assert_eq!(WINDOW.lock().unwrap_or_else(|e| e.into_inner()).1, None);
    }

    #[test]
    fn cut_of_unknown_is_no_cut() {
        assert!(!cut_of(0));
    }
}
