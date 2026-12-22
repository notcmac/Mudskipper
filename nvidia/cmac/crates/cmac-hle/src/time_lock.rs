//! `CMAC_TIME_OF_DAY=<hh:mm>` (twin of the AMD engine's `MUD_TIME_OF_DAY`;
//! off unless set): the game's clock locked at that time for the whole run,
//! so every benchmark run has the same light. Ported from Mudskipper's AMD
//! engine (`mudskipper-hle` `time_lock.rs`, 2026-12-22), on the Cheats tab's
//! own ground here: the same game build and image offsets as
//! [`crate::title_cheats`], whose comparison of the game's clock set ("set
//! clock", `+0x1ab9b20`) it waits for, and whose call-in it runs from
//! ([`crate::title_cheats::update_point`], the settings manager's update
//! condition: every frame, on the game's update thread, in the world too).
//!
//! How the game keeps its time of day (image offsets):
//!
//! - The clock: eight `i32` at `+0xab5cdc0` (weekday, day, month, year, hour,
//!   minute, second, ms); the Cheats tab reads hour and minute at `+0xab5cdd0`.
//! - Its per-frame tick (`+0x15120b0`) moves it on a minute at a time; paused
//!   (among others the byte `[+0x7f028ea]` at 1, which only the tick reads)
//!   it moves nothing and keeps its step values itself.
//! - The set (`+0x1ab9b20(h, m, s)`) writes the time and the step values and
//!   tells the game's listeners of the jump; the date stays (the save's day
//!   and its weather).
//!
//! Every update, once the player is in the world: the clock not at `hh:mm`,
//! the game's set (at most once a second; a set after the first is counted
//! and logged: something moved the clock); at `hh:mm`, the pause byte set to
//! 1 so the tick takes its own paused path. The tick's bytes are compared
//! first (another build: the lock stays off and says so).
//!
//! The log says each stage with the AMD engine's words (armed, set, held, a
//! warning when the clock is not held 60 s after the player appears); the
//! black box gets the setting `time_of_day` (`hh:mm held`, or why not) and
//! the meta `time_of_day.sets`.

use std::sync::Mutex;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};

/// The clock's hour and minute (`i32` each).
const CLOCK_HOUR: usize = 0xab5_cdd0;
const CLOCK_MINUTE: usize = CLOCK_HOUR + 4;
/// `+0x15120b0`: the clock's per-frame tick.
const TICK: usize = 0x151_20b0;
/// The tick from its start through its paused path (the AMD engine's
/// comparison, the same build).
const TICK_HEX: &str = "565755534883ec58c5f8297c2440c5f829742430c60565dfdc0700e8200e0eff488d0de9ac6409bab207000089c6e8ddfce30389c32b0509089f06c5fa2ac0c5fa593d197dc404890593888607e89e23b2ff89c789c0803dd3c16a0900891de1079f06c4e1f22af0c5c259c6c5fa1105940505077539e87595a60384c07530803dabc16a09007527e85317b00184c07512833d94079f06017409803d99079f060175212b3597079f0689358d079f06";
/// The byte the tick pauses on at 1 (in the compared bytes).
const PAUSED: usize = 0x7f0_28ea;
/// `+0x1ab9b20(hours, minutes, seconds)`: the clock set (the Cheats tab's
/// "set clock", compared there).
const SET_CLOCK: usize = 0x1ab_9b20;
/// `[+0xab56e38]`: the player's ped (0 before the world).
const PLAYER_PED: usize = 0xab5_6e38;
/// The least time between two sets.
const SET_EVERY: Duration = Duration::from_secs(1);
/// Not held this long after the player first appears: a warning.
const HELD_WITHIN: Duration = Duration::from_secs(60);
/// Sets again past this many: a warning, once.
const SETS_WARN: u64 = 30;

/// The time asked for: hours 0-23, minutes 0-59.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Time {
    pub(crate) hour: u32,
    pub(crate) minute: u32,
}

impl std::fmt::Display for Time {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:02}:{:02}", self.hour, self.minute)
    }
}

/// `hh:mm` (or `h:mm`); `None` for anything else.
pub(crate) fn parse(text: &str) -> Option<Time> {
    let (h, m) = text.trim().split_once(':')?;
    let ok = |s: &str| !s.is_empty() && s.len() <= 2 && s.bytes().all(|b| b.is_ascii_digit());
    if !ok(h) || !ok(m) || m.len() != 2 {
        return None;
    }
    let (hour, minute) = (h.parse().ok()?, m.parse().ok()?);
    (hour < 24 && minute < 60).then_some(Time { hour, minute })
}

/// The switch, read once: `None` unset (or not a time: said once).
fn asked() -> Option<Time> {
    static ASKED: OnceLock<Option<Time>> = OnceLock::new();
    *ASKED.get_or_init(|| {
        let value = std::env::var("CMAC_TIME_OF_DAY").ok().filter(|v| !v.trim().is_empty())?;
        let time = parse(&value);
        match time {
            Some(t) => {
                tracing::info!(time = %t, "CMAC_TIME_OF_DAY: armed: the game's clock is to be locked at {t} once the player is in the world (driven every frame from the settings condition)");
                mudskipper_blackbox::setting("time_of_day", &format!("{t} armed"));
            }
            None => {
                tracing::warn!(value = %value, "CMAC_TIME_OF_DAY: not a time (hh:mm, 00:00 to 23:59): the clock is not locked");
                mudskipper_blackbox::setting("time_of_day", &format!("off: {value:?} is not hh:mm"));
            }
        }
        time
    })
}

/// What one update does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    /// No player yet, or a set too recent: nothing.
    Wait,
    /// The clock is not at the time: the game's set.
    Set,
    /// At the time: the minute's step held.
    Hold,
}

/// What to do with the clock at `now` (hour, minute) and the last set
/// `since` ago (`None`: never). Pure.
pub(crate) fn step(target: Time, player: bool, now: (u32, u32), since: Option<Duration>) -> Step {
    if !player {
        Step::Wait
    } else if now != (target.hour, target.minute) {
        if since.is_some_and(|s| s < SET_EVERY) { Step::Wait } else { Step::Set }
    } else {
        Step::Hold
    }
}

/// Where the lock is (the update thread's side).
struct State {
    /// The comparison (`Err`: why not), once the Cheats tab has compared.
    checked: Option<Result<(), String>>,
    last_set: Option<Instant>,
    sets: u64,
    player_at: Option<Instant>,
    warned: bool,
}

static STATE: Mutex<State> = Mutex::new(State { checked: None, last_set: None, sets: 0, player_at: None, warned: false });
static HELD: AtomicBool = AtomicBool::new(false);

/// The game's code compared: the Cheats tab's clock set, and the tick here.
/// `None` while the Cheats tab has not compared yet.
fn check(base: usize) -> Option<Result<(), String>> {
    use crate::title_cheats::{Cheat, offered, read, same};
    match offered(Cheat::SetHour(0))? {
        Ok(()) => {}
        Err(why) => return Some(Err(format!("the game's clock set: {why}"))),
    }
    let tick: Vec<u8> = (0..TICK_HEX.len() / 2).filter_map(|i| u8::from_str_radix(&TICK_HEX[2 * i..2 * i + 2], 16).ok()).collect();
    Some(match read(base + TICK, tick.len()) {
        Some(live) if same(&live, &tick).is_ok() => Ok(()),
        _ => Err(format!("the game's clock tick (+{TICK:#x}) is not the one expected (another build?)")),
    })
}

/// The game called in on its update thread
/// ([`crate::title_cheats::update_point`]). Must not unwind into the game.
pub(crate) fn update_point(base: usize) {
    let Some(time) = asked() else { return };
    let _ = std::panic::catch_unwind(|| update(base, time));
}

fn update(base: usize, time: Time) {
    use crate::title_cheats::peek;
    let mut s = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if s.checked.is_none() {
        let Some(c) = check(base) else { return };
        match &c {
            Ok(()) => tracing::info!("CMAC_TIME_OF_DAY: bytes ok: the game's clock tick (+{TICK:#x}) and set (+{SET_CLOCK:#x}) are the ones expected"),
            Err(why) => {
                tracing::warn!(why = %why, "CMAC_TIME_OF_DAY: bytes NOT ok: the clock is not locked");
                mudskipper_blackbox::setting("time_of_day", &format!("{time} not held: {why}"));
            }
        }
        s.checked = Some(c);
    }
    if !matches!(s.checked, Some(Ok(()))) {
        return;
    }
    let ped = peek(base + PLAYER_PED, 8).unwrap_or(0);
    let Some(hour) = peek(base + CLOCK_HOUR, 4) else { return };
    let Some(minute) = peek(base + CLOCK_MINUTE, 4) else { return };
    let (hour, minute) = (hour as u32, minute as u32);
    if ped != 0 && s.player_at.is_none() {
        s.player_at = Some(Instant::now());
        tracing::info!(clock = format_args!("{hour:02}:{minute:02}"), "CMAC_TIME_OF_DAY: the player is in the world; the clock should be held within {} s", HELD_WITHIN.as_secs());
    }
    if !HELD.load(Relaxed) && !s.warned && s.player_at.is_some_and(|t| t.elapsed() >= HELD_WITHIN) {
        s.warned = true;
        tracing::warn!(clock = format_args!("{hour:02}:{minute:02}"), sets = s.sets, "CMAC_TIME_OF_DAY: the clock is NOT held {} s after the player appeared: the light is not locked", HELD_WITHIN.as_secs());
        mudskipper_blackbox::setting("time_of_day", &format!("{time} not held {} s after the player appeared", HELD_WITHIN.as_secs()));
    }
    match step(time, ped != 0, (hour, minute), s.last_set.map(|t| t.elapsed())) {
        Step::Wait => {}
        Step::Set => {
            type Set = unsafe extern "system" fn(u32, u32, u32);
            // SAFETY: the game's own set (its bytes compared by the Cheats
            // tab), with the arguments its callers pass, on its update thread.
            unsafe { std::mem::transmute::<usize, Set>(base + SET_CLOCK)(time.hour, time.minute, 0) };
            s.last_set = Some(Instant::now());
            s.sets += 1;
            let now = (peek(base + CLOCK_HOUR, 4).unwrap_or(99), peek(base + CLOCK_MINUTE, 4).unwrap_or(99));
            let (was, now) = (format!("{hour:02}:{minute:02}"), format!("{:02}:{:02}", now.0, now.1));
            if s.sets == 1 {
                tracing::info!(was = %was, now = %now, "CMAC_TIME_OF_DAY: set: the game's clock set to {time}");
            } else {
                tracing::info!(was = %was, now = %now, sets_again = s.sets - 1, "CMAC_TIME_OF_DAY: the game moved the clock (a script, a load, the Cheats tab): set to {time} again");
                mudskipper_blackbox::setting("time_of_day_set", &format!("{was} -> {now} (again {})", s.sets - 1));
                if s.sets > SETS_WARN && !s.warned {
                    s.warned = true;
                    tracing::warn!(sets_again = s.sets - 1, "CMAC_TIME_OF_DAY: something keeps moving the game's clock; the light may not be the same as other runs'");
                }
            }
            mudskipper_blackbox::set_meta("time_of_day.sets", &s.sets.to_string());
        }
        Step::Hold => {
            // SAFETY: the game's own byte (the compared tick's operand),
            // written as the game writes it (0 or 1), on its update thread.
            unsafe { ((base + PAUSED) as *mut u8).write_volatile(1) };
            if !HELD.swap(true, Relaxed) {
                tracing::info!(sets = s.sets, "CMAC_TIME_OF_DAY: held: the game's clock is held at {time}");
                mudskipper_blackbox::setting("time_of_day", &format!("{time} held"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_times() {
        assert_eq!(parse("06:30"), Some(Time { hour: 6, minute: 30 }));
        assert_eq!(parse("6:05"), Some(Time { hour: 6, minute: 5 }));
        assert_eq!(parse(" 23:59 "), Some(Time { hour: 23, minute: 59 }));
        assert_eq!(parse("00:00"), Some(Time { hour: 0, minute: 0 }));
        for bad in ["24:00", "12:60", "12", "12:5", "1230", "-1:00", "12:00:00", "a:bc", "", ":30", "123:00"] {
            assert_eq!(parse(bad), None, "{bad}");
        }
        assert_eq!(Time { hour: 7, minute: 5 }.to_string(), "07:05");
    }

    #[test]
    fn steps() {
        let t = Time { hour: 12, minute: 0 };
        assert_eq!(step(t, false, (9, 15), None), Step::Wait, "no player: nothing");
        assert_eq!(step(t, true, (9, 15), None), Step::Set, "the first set");
        assert_eq!(step(t, true, (12, 1), Some(Duration::from_millis(300))), Step::Wait, "at most a set a second");
        assert_eq!(step(t, true, (12, 1), Some(Duration::from_secs(2))), Step::Set, "moved: set again");
        assert_eq!(step(t, true, (12, 0), Some(Duration::from_millis(10))), Step::Hold, "at the time: held");
    }

    #[test]
    fn the_tick_is_whole_bytes() {
        assert_eq!(TICK_HEX.len() % 2, 0);
        assert!(TICK_HEX.bytes().all(|b| b.is_ascii_hexdigit()));
    }
}
