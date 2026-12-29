//! The title's sim step (interfaces §1.17, L22): how much game time lies between real frame N and N+1, the
//! denominator of every slide's motion fraction (`a = (target − shown_N) / sim_step`, `spacing.md` §4).
//!
//! Two sources, chosen by `CMAC_AMD_MUDVISION_SIMSTEP` ([`super::switches::SimSource`]):
//! - **tick** (default): the gap between the last two starts of the title's in-game tick, as Anti-Lag 2's tick
//!   hook stores them while Mud-Vision runs (`crate::antilag::tick_times`). Each tick reads the pad and steps the
//!   game once, so the gap between two tick starts is the game time between their two frames.
//! - **hook**: the title's own game-timer step, read after each in-game tick by the cmac app's tick detour
//!   (`apps/cmac` `hooks.rs` `game_step_read`, the record from `cmac_game::hooks::Hooks::game_timer`) and handed
//!   in as seconds ([`cmac_mudvision_simstep_seconds`] -> [`hook_value`]). The detour reads only while
//!   [`hook_wanted`]. A build without the record, or a hook value older than [`HOOK_FRESH_US`], falls back to the
//!   tick gap; the black box's 1011 `aux` says which source was really used.
//!
//! A frame's step is read once, the first time it is asked for, and kept ([`step_of`] gives the same value for
//! the same N to every slide of N). A step of 0 means paused: ticks stopped (none for [`STALE_US`]) or the hook
//! said 0. A step that is not sane (0 between two ticks, or over [`MAX_STEP_US`]) is unknown: `None`.
//!
//! Nothing here runs unless `super::on()`. Black box: 1011 `mudvision_simstep` every 5 s
//! (aux source, p step_us_p50, step_us_p99, zero_steps, frames).

use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use super::frame::FrameId;
use super::switches::SimSource;

/// The longest sane step (4 fps): a longer tick gap is a load or a hitch, not a step to warp across.
pub(crate) const MAX_STEP_US: u32 = 250_000;
/// No tick for this long: the title is not stepping (paused, a menu, a load), so the step is 0.
pub(crate) const STALE_US: u64 = 250_000;
/// A hook value older than this is not used (the hook stopped coming).
pub(crate) const HOOK_FRESH_US: u64 = 250_000;
/// The 1011 window.
const WINDOW: Duration = Duration::from_secs(5);

/// Which source gave a frame's step (1011 aux).
#[repr(u16)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Source {
    None = 0,
    Tick = 1,
    Hook = 2,
}

/// N's sim step: the hook value when asked for and fresh, else the tick gap. Read once per N, then kept.
/// `None`: not Mud-Vision, or no sane step known. `Some(ZERO)`: paused.
pub(crate) fn step_of(n: FrameId) -> Option<Duration> {
    if !super::on() {
        return None;
    }
    let (us, first) = {
        let mut s = state();
        match s.latches.get(n) {
            Some(us) => (us, false),
            None => {
                let freq = qpc_frequency();
                let now = qpc_now();
                let tick = from_ticks(tick_times(), now, freq);
                let hook = from_hook(s.hook, now, freq);
                let (us, source) = choose(super::config().sim, hook, tick);
                s.latches.put(n, us);
                s.window.add(us, source, Instant::now());
                (us, true)
            }
        }
    };
    if first {
        if let Some(frame) = super::frame::ring().get_mut(n) {
            frame.sim_step_us = us;
        }
        say();
    }
    us.map(|us| Duration::from_micros(u64::from(us)))
}

/// Whether the cmac app's tick detour should read the title's game-timer step: Mud-Vision on and
/// `CMAC_AMD_MUDVISION_SIMSTEP=hook`. One atomic load while Mud-Vision is off.
pub(crate) fn hook_wanted() -> bool {
    super::on() && super::config().sim == SimSource::Hook
}

/// The game-timer step the title just took (µs), from the tick detour's read of its timer. 0 = paused;
/// over [`MAX_STEP_US`] is refused. Nothing unless `super::on()`.
pub(crate) fn hook_value(us: u32) {
    if !super::on() || us > MAX_STEP_US {
        return;
    }
    state().hook = Some((us, qpc_now()));
}

/// Every 5 s (at the first step read after the window ends): 1011.
fn say() {
    let due = state().window.take_if_due(Instant::now());
    if let Some((aux, p)) = due {
        super::events::emit(super::events::SIMSTEP, aux, p);
    }
}

// The cmac app's entry points (`apps/cmac` `hooks.rs` `mudvision_simstep`), reached by symbol because this module
// is private to cmac-gpu (as `inputcam`'s taps).

#[unsafe(no_mangle)]
pub extern "C" fn cmac_mudvision_simstep_wanted() -> bool {
    hook_wanted()
}

/// The title's game-timer step in seconds, as its timer record holds it.
#[unsafe(no_mangle)]
pub extern "C" fn cmac_mudvision_simstep_seconds(step: f32) {
    if let Some(us) = from_seconds(step) {
        hook_value(us);
    }
}

// ---- pure parts (tested) ----

/// The timer's step (seconds) in µs, rounded; `None` for a step that is not a number, below 0 or over
/// [`MAX_STEP_US`] (a load or a hitch, as the tick gap's limit).
pub(crate) fn from_seconds(step: f32) -> Option<u32> {
    if !step.is_finite() || step < 0.0 {
        return None;
    }
    let us = (f64::from(step) * 1_000_000.0).round();
    (us <= f64::from(MAX_STEP_US)).then_some(us as u32)
}

/// The tick gap in µs from the last two tick starts (QPC). `Some(0)` when ticks stopped for [`STALE_US`];
/// `None` without two ordered ticks, a known frequency or a sane gap.
pub(crate) fn from_ticks(ticks: Option<(i64, i64)>, now: i64, freq: i64) -> Option<u32> {
    let (earlier, later) = ticks?;
    if freq <= 0 || earlier <= 0 || later < earlier {
        return None;
    }
    if micros(now.saturating_sub(later), freq) > STALE_US {
        return Some(0);
    }
    let gap = micros(later - earlier, freq);
    (gap > 0 && gap <= u64::from(MAX_STEP_US)).then_some(gap as u32)
}

/// The hook's last value (µs, its QPC time) if it came within [`HOOK_FRESH_US`].
pub(crate) fn from_hook(hook: Option<(u32, i64)>, now: i64, freq: i64) -> Option<u32> {
    let (us, at) = hook?;
    (freq > 0 && now >= at && micros(now - at, freq) <= HOOK_FRESH_US && us <= MAX_STEP_US).then_some(us)
}

/// The step the switch asks for: `hook` falls back to the tick gap.
pub(crate) fn choose(sim: SimSource, hook: Option<u32>, tick: Option<u32>) -> (Option<u32>, Source) {
    match (sim, hook, tick) {
        (SimSource::Hook, Some(us), _) => (Some(us), Source::Hook),
        (_, _, Some(us)) => (Some(us), Source::Tick),
        _ => (None, Source::None),
    }
}

fn micros(ticks: i64, freq: i64) -> u64 {
    if ticks <= 0 || freq <= 0 {
        return 0;
    }
    (i128::from(ticks) * 1_000_000 / i128::from(freq)).min(i128::from(u64::MAX)) as u64
}

/// The steps already read, by frame (the last 8 frames).
#[derive(Default)]
pub(crate) struct Latches {
    kept: [Option<(FrameId, Option<u32>)>; 8],
}

impl Latches {
    /// `Some(step)` when `n` was read (the step itself may be unknown).
    pub(crate) fn get(&self, n: FrameId) -> Option<Option<u32>> {
        self.kept[slot(n)].filter(|(id, _)| *id == n).map(|(_, us)| us)
    }

    pub(crate) fn put(&mut self, n: FrameId, us: Option<u32>) {
        self.kept[slot(n)] = Some((n, us));
    }
}

fn slot(n: FrameId) -> usize {
    (n.0 % 8) as usize
}

/// 1011's window: the known steps, zero steps, frames and the sources used.
#[derive(Default)]
pub(crate) struct Window {
    began: Option<Instant>,
    steps: Vec<u32>,
    zero_steps: u64,
    frames: u64,
    by_source: [u64; 3],
}

impl Window {
    pub(crate) fn add(&mut self, us: Option<u32>, source: Source, now: Instant) {
        self.began.get_or_insert(now);
        self.frames += 1;
        self.by_source[source as usize] += 1;
        match us {
            Some(0) => self.zero_steps += 1,
            Some(us) => self.steps.push(us),
            None => {}
        }
    }

    /// When 5 s have passed since the window began: (aux = the source most used, p = step_us_p50,
    /// step_us_p99, zero_steps, frames), and a new window.
    pub(crate) fn take_if_due(&mut self, now: Instant) -> Option<(u16, [u64; 4])> {
        let began = self.began?;
        if now.saturating_duration_since(began) < WINDOW {
            return None;
        }
        let done = std::mem::take(self);
        let mut steps = done.steps;
        let [_, p50, _, p99] = super::events::percentiles(&mut steps);
        // Ties go to the later source (hook over tick over none).
        let aux = (0..3).rev().max_by_key(|&i| done.by_source[i]).unwrap_or(0) as u16;
        Some((aux, [u64::from(p50), u64::from(p99), done.zero_steps, done.frames]))
    }
}

// ---- state and clocks ----

#[derive(Default)]
struct State {
    hook: Option<(u32, i64)>,
    latches: Latches,
    window: Window,
}

fn state() -> std::sync::MutexGuard<'static, State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    STATE.get_or_init(Mutex::default).lock().unwrap_or_else(PoisonError::into_inner)
}

/// The tick source (Anti-Lag 2's tick hook stores them while Mud-Vision runs).
fn tick_times() -> Option<(i64, i64)> {
    crate::antilag::tick_times()
}

fn qpc_now() -> i64 {
    let mut count = 0;
    // SAFETY: a valid out pointer.
    unsafe { windows_sys::Win32::System::Performance::QueryPerformanceCounter(&mut count) };
    count
}

fn qpc_frequency() -> i64 {
    static FREQ: OnceLock<i64> = OnceLock::new();
    *FREQ.get_or_init(|| {
        let mut freq = 0;
        // SAFETY: a valid out pointer.
        unsafe { windows_sys::Win32::System::Performance::QueryPerformanceFrequency(&mut freq) };
        freq
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const F: i64 = 10_000_000; // a 10 MHz QPC: 10 ticks a µs

    #[test]
    fn tick_gap_in_micros() {
        // 16 667 µs between two ticks, asked 2 ms after the later one.
        assert_eq!(from_ticks(Some((1_000_000, 1_166_670)), 1_186_670, F), Some(16_667));
    }

    #[test]
    fn tick_gap_unknown_without_two_ordered_ticks() {
        assert_eq!(from_ticks(None, 5, F), None);
        assert_eq!(from_ticks(Some((0, 100)), 100, F), None, "earlier never stored");
        assert_eq!(from_ticks(Some((200, 100)), 200, F), None, "out of order");
        assert_eq!(from_ticks(Some((100, 100)), 100, F), None, "a zero gap is not a step");
        assert_eq!(from_ticks(Some((100, 200)), 200, 0), None, "no frequency");
    }

    #[test]
    fn tick_gap_over_the_longest_step_is_unknown() {
        let later = 1 + i64::from(MAX_STEP_US) * 10 + 10;
        assert_eq!(from_ticks(Some((1, later)), later, F), None);
        let at_most = 1 + i64::from(MAX_STEP_US) * 10;
        assert_eq!(from_ticks(Some((1, at_most)), at_most, F), Some(MAX_STEP_US));
    }

    #[test]
    fn stopped_ticks_read_as_paused() {
        let later = 1_166_670;
        let stale = later + (STALE_US as i64) * 10 + 10;
        assert_eq!(from_ticks(Some((1_000_000, later)), stale, F), Some(0));
        assert_eq!(from_ticks(Some((1_000_000, later)), later + (STALE_US as i64) * 10, F), Some(16_667));
    }

    #[test]
    fn hook_value_used_only_while_fresh_and_sane() {
        assert_eq!(from_hook(Some((16_667, 100)), 100 + 10 * 1000, F), Some(16_667));
        assert_eq!(from_hook(Some((0, 100)), 200, F), Some(0), "the hook's 0 is a pause");
        assert_eq!(from_hook(Some((16_667, 100)), 100 + (HOOK_FRESH_US as i64) * 10 + 10, F), None, "stale");
        assert_eq!(from_hook(Some((MAX_STEP_US + 1, 100)), 200, F), None, "not sane");
        assert_eq!(from_hook(Some((16_667, 300)), 200, F), None, "from the future");
        assert_eq!(from_hook(None, 200, F), None);
    }

    #[test]
    fn hook_falls_back_to_the_tick_gap() {
        assert_eq!(choose(SimSource::Hook, Some(8_000), Some(16_000)), (Some(8_000), Source::Hook));
        assert_eq!(choose(SimSource::Hook, None, Some(16_000)), (Some(16_000), Source::Tick));
        assert_eq!(choose(SimSource::Tick, Some(8_000), Some(16_000)), (Some(16_000), Source::Tick));
        assert_eq!(choose(SimSource::Tick, Some(8_000), None), (None, Source::None), "tick never reads the hook");
        assert_eq!(choose(SimSource::Hook, None, None), (None, Source::None));
    }

    #[test]
    fn a_frame_keeps_its_first_step() {
        let mut l = Latches::default();
        assert_eq!(l.get(FrameId(5)), None);
        l.put(FrameId(5), Some(16_000));
        assert_eq!(l.get(FrameId(5)), Some(Some(16_000)));
        l.put(FrameId(6), None);
        assert_eq!(l.get(FrameId(6)), Some(None), "unknown is kept too");
        // Frame 13 takes 5's slot: 5 is no longer known, 13 is.
        l.put(FrameId(13), Some(20_000));
        assert_eq!(l.get(FrameId(5)), None);
        assert_eq!(l.get(FrameId(13)), Some(Some(20_000)));
    }

    #[test]
    fn window_says_every_five_seconds() {
        let t0 = Instant::now();
        let mut w = Window::default();
        assert_eq!(w.take_if_due(t0 + WINDOW), None, "empty");
        for i in 0..98u32 {
            w.add(Some(16_000 + i), Source::Tick, t0);
        }
        w.add(Some(0), Source::Tick, t0);
        w.add(None, Source::None, t0);
        assert_eq!(w.take_if_due(t0 + Duration::from_secs(4)), None, "not yet");
        let (aux, p) = w.take_if_due(t0 + WINDOW).expect("due");
        assert_eq!(aux, Source::Tick as u16);
        // 98 steps 16 000..16 097: p50 = the 49th = 16 048, p99 = ceil(97.02) = 98th = 16 097.
        assert_eq!(p, [16_048, 16_097, 1, 100]);
        assert_eq!(w.take_if_due(t0 + WINDOW * 2), None, "a new window");
    }

    #[test]
    fn window_aux_is_the_source_most_used() {
        let t0 = Instant::now();
        let mut w = Window::default();
        w.add(Some(8_000), Source::Hook, t0);
        w.add(Some(8_000), Source::Hook, t0);
        w.add(Some(16_000), Source::Tick, t0);
        assert_eq!(w.take_if_due(t0 + WINDOW).map(|(aux, _)| aux), Some(Source::Hook as u16));
    }

    #[test]
    fn timer_seconds_to_micros() {
        assert_eq!(from_seconds(0.016_667), Some(16_667));
        assert_eq!(from_seconds(1.0 / 30.0), Some(33_333));
        assert_eq!(from_seconds(0.0), Some(0), "the paused timer's 0 is a pause");
        assert_eq!(from_seconds(0.25), Some(MAX_STEP_US));
        assert_eq!(from_seconds(0.250_01), None, "over the longest step");
        assert_eq!(from_seconds(-0.001), None);
        assert_eq!(from_seconds(f32::NAN), None);
        assert_eq!(from_seconds(f32::INFINITY), None);
    }

    #[test]
    fn nothing_while_off() {
        // The tests' card is never Mud-Vision's: no step, the detour is not asked to read, and the hook
        // stores nothing.
        assert!(!hook_wanted());
        assert!(!cmac_mudvision_simstep_wanted());
        hook_value(16_000);
        cmac_mudvision_simstep_seconds(0.016);
        assert!(state().hook.is_none());
        assert_eq!(step_of(FrameId(1)), None);
    }
}
