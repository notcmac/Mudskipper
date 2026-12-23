//! The stand-in pad's scripted presses, `CMAC_KEYS` (the launcher hands a
//! typed `MUD_KEYS` on under this name): Mudskipper's AMD engine's switch,
//! the same text, so the test scripts (`claude-tools\test-run.ps1` `-Sway`,
//! `-Move`, `-Drive`, `-MenuCycle`) drive either engine unchanged. Ported
//! from Mudskipper's AMD engine (`mudskipper-hle` `gameinput.rs`
//! `parse_keys`, 2026-12-22).
//!
//! `<at>:<what>,...`: each pressed 0.2 s from `<at>` seconds after the title
//! got its input (`cmac_gpu::pipeline::input_given_at`, the end of the
//! pipelines' hold, as `CMAC_INPUT_SCRIPT`'s `i` steps count); `<from>-<to>:`
//! all that time; `<at>+<held>:` held that long from `<at>`. What:
//!
//! - a key of the keyboard's stand-in pad, by its table (`FALLBACK_BUTTONS`):
//!   `Enter` (A), `Esc` (Menu), `Tab` (View), `Back` (B), `Up`/`Down`/`Left`/
//!   `Right` (the pad's cross), `X`, `Y`, `Q`/`E` (shoulders), `F`/`H` (stick
//!   presses); `W`/`A`/`S`/`D` the left stick, `I`/`J`/`K`/`L` the right,
//!   `Z`/`C` the triggers;
//! - a stick, `LeftStickUp`, `LeftStickDown`, `LeftStickLeft`,
//!   `LeftStickRight` and the same of `RightStick` (any case), all the way or
//!   by `*<0 to 1>`;
//! - a pad button straight: `PadMenu` (`PadStart`), `PadView` (`PadBack`),
//!   `PadA`, `PadB`, `PadX`, `PadY`, `PadLB`, `PadRB`, `PadL3`, `PadR3`,
//!   `PadUp`, `PadDown`, `PadLeft`, `PadRight`; a trigger, `PadRT`/`PadLT`
//!   (by `*<0 to 1>`).
//!
//! Entries that say nothing known are left out (counted in the log line).
//! Sticks held at once add up, each axis within -1 and 1, as on the AMD
//! engine. Everything lands on host pad slot 0, with or without focus
//! (`script::Scripted`), whatever the keys' table or a pad connected says.

use std::time::Duration;

use super::{
    A, B, DOWN, FALLBACK_BUTTONS, LEFT, LEFT_SHOULDER, LEFT_STICK, MENU, RIGHT, RIGHT_SHOULDER,
    RIGHT_STICK, UP, VIEW, X, Y,
};

/// What an entry presses.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Press {
    /// Pad buttons.
    Button(u32),
    /// A stick pushed: the right one (the camera) or the left (moving), x
    /// and y from -1 to 1, up positive.
    Stick { right: bool, x: f32, y: f32 },
    /// A trigger, the right one or the left, 0 to 1.
    Trigger { right: bool, value: f32 },
}

/// One entry: from, to (since the title got its input), what.
pub(super) type Span = (Duration, Duration, Press);

/// What the spans hold at a moment: buttons, each stick (`None`: no span
/// holds it), each trigger.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Held {
    pub buttons: u32,
    pub sticks: [Option<(f32, f32)>; 2],
    pub triggers: [Option<f32>; 2],
}

/// A press of 0.2 s, as the AMD engine's.
const TAP: Duration = Duration::from_millis(200);

/// The spans of `list`, and how many entries were left out.
pub(super) fn parse(list: &str) -> (Vec<Span>, usize) {
    let mut spans = Vec::new();
    let mut left_out = 0;
    for entry in list.split(',').map(str::trim).filter(|e| !e.is_empty()) {
        let parsed = (|| {
            let (at, what) = entry.split_once(':')?;
            let presses = presses_of(what.trim())?;
            let time = |t: &str| Duration::try_from_secs_f64(t.trim().parse().ok()?).ok();
            let (from, to) = if let Some((from, to)) = at.split_once('-') {
                (time(from)?, time(to)?)
            } else if let Some((from, held)) = at.split_once('+') {
                (time(from)?, time(from)? + time(held)?)
            } else {
                (time(at)?, time(at)? + TAP)
            };
            Some(presses.into_iter().map(move |p| (from, to, p)))
        })();
        match parsed {
            Some(p) => spans.extend(p),
            None => left_out += 1,
        }
    }
    (spans, left_out)
}

/// A pad button by its name after `Pad` (lower case).
fn pad_button(name: &str) -> Option<u32> {
    Some(match name {
        "menu" | "start" => MENU,
        "view" | "back" => VIEW,
        "a" => A,
        "b" => B,
        "x" => X,
        "y" => Y,
        "lb" => LEFT_SHOULDER,
        "rb" => RIGHT_SHOULDER,
        "l3" => LEFT_STICK,
        "r3" => RIGHT_STICK,
        "up" => UP,
        "down" => DOWN,
        "left" => LEFT,
        "right" => RIGHT,
        _ => return None,
    })
}

/// What one entry's `what` presses (a key of the stand-in's table may be
/// two axes' worth: none here, but kept a list for the keys' sticks).
fn presses_of(what: &str) -> Option<Vec<Press>> {
    let (name, strength) = match what.split_once('*') {
        Some((name, s)) => (name.trim(), s.trim().parse::<f32>().ok().filter(|s| (0.0..=1.0).contains(s))?),
        None => (what, 1.0),
    };
    let lower = name.to_ascii_lowercase();
    if let Some(button) = lower.strip_prefix("pad").and_then(pad_button) {
        return Some(vec![Press::Button(button)]);
    }
    match lower.as_str() {
        "padrt" => return Some(vec![Press::Trigger { right: true, value: strength }]),
        "padlt" => return Some(vec![Press::Trigger { right: false, value: strength }]),
        _ => {}
    }
    let stick = [("leftstick", false), ("rightstick", true)]
        .into_iter()
        .find_map(|(prefix, right)| lower.strip_prefix(prefix).map(|way| (right, way)));
    if let Some((right, way)) = stick {
        let (x, y) = way_of(way)?;
        return Some(vec![Press::Stick { right, x: x * strength, y: y * strength }]);
    }
    key(name).map(|p| vec![p])
}

/// A stick's way: x, y.
fn way_of(way: &str) -> Option<(f32, f32)> {
    Some(match way {
        "up" => (0.0, 1.0),
        "down" => (0.0, -1.0),
        "left" => (-1.0, 0.0),
        "right" => (1.0, 0.0),
        _ => return None,
    })
}

/// A key's press through the keyboard's stand-in pad (`FALLBACK_BUTTONS`
/// and `fallback`'s sticks and triggers).
fn key(name: &str) -> Option<Press> {
    let vk = match name {
        "Enter" => 0x0D,
        "Esc" => 0x1B,
        "Tab" => 0x09,
        "Back" => 0x08,
        "Up" => 0x26,
        "Down" => 0x28,
        "Left" => 0x25,
        "Right" => 0x27,
        k if k.len() == 1 && k.as_bytes()[0].is_ascii_alphanumeric() => k.as_bytes()[0].to_ascii_uppercase(),
        _ => return None,
    };
    if let Some(&(_, bit)) = FALLBACK_BUTTONS.iter().find(|(k, _)| *k == vk) {
        return Some(Press::Button(bit));
    }
    let stick = |right, way| way_of(way).map(|(x, y)| Press::Stick { right, x, y });
    match vk {
        b'W' => stick(false, "up"),
        b'S' => stick(false, "down"),
        b'A' => stick(false, "left"),
        b'D' => stick(false, "right"),
        b'I' => stick(true, "up"),
        b'K' => stick(true, "down"),
        b'J' => stick(true, "left"),
        b'L' => stick(true, "right"),
        b'Z' => Some(Press::Trigger { right: false, value: 1.0 }),
        b'C' => Some(Press::Trigger { right: true, value: 1.0 }),
        _ => None,
    }
}

/// What `spans` hold `now` after the title got its input.
pub(super) fn held_at(spans: &[Span], now: Duration) -> Held {
    let mut held = Held::default();
    for &(from, to, press) in spans {
        if !(from..to).contains(&now) {
            continue;
        }
        match press {
            Press::Button(bit) => held.buttons |= bit,
            Press::Stick { right, x, y } => {
                let s = held.sticks[usize::from(right)].get_or_insert((0.0, 0.0));
                *s = (s.0 + x, s.1 + y);
            }
            Press::Trigger { right, value } => {
                let t = held.triggers[usize::from(right)].get_or_insert(0.0);
                *t = t.max(value);
            }
        }
    }
    for s in held.sticks.iter_mut().flatten() {
        *s = (s.0.clamp(-1.0, 1.0), s.1.clamp(-1.0, 1.0));
    }
    held
}

/// When the last span ends (for the log).
pub(super) fn last_end(spans: &[Span]) -> Duration {
    spans.iter().map(|s| s.1).max().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(secs: f64) -> Duration {
        Duration::from_secs_f64(secs)
    }

    /// The AMD engine's own test text reads the same here.
    #[test]
    fn the_amd_engines_entries_read_the_same() {
        let (spans, left_out) =
            parse("10:Enter, 30-90:LeftStickUp,40-45:rightstickright*0.5,50-60:W,61:Nothing,70-71:LeftStickUp*2");
        // `Nothing` and a strength over 1 are left out.
        assert_eq!(left_out, 2);
        assert_eq!(spans.len(), 4);
        assert_eq!(spans[0], (s(10.0), s(10.2), Press::Button(A)));
        assert_eq!(spans[2], (s(40.0), s(45.0), Press::Stick { right: true, x: 0.5, y: 0.0 }));
        assert_eq!(held_at(&spans, s(10.1)).buttons, A);
        assert_eq!(held_at(&spans, s(10.2)).buttons, 0);
        let h = held_at(&spans, s(42.0));
        assert_eq!(h.sticks, [Some((0.0, 1.0)), Some((0.5, 0.0))]);
        // W walks the left stick too: added, within 1.
        assert_eq!(held_at(&spans, s(55.0)).sticks[0], Some((0.0, 1.0)));
        assert_eq!(held_at(&spans, s(95.0)), Held::default());
    }

    #[test]
    fn the_test_scripts_entries_are_read() {
        // As test-run.ps1 writes them: Enter on a grid, the sway, a drive,
        // a menu cycle with `+` holds.
        let text = "20:Enter,24:Enter,68-70:RightStickRight*0.25,73-75:RightStickLeft*0.25,125-1025:PadRT,\
                    125-1025:LeftStickUp,125-1025:PadL3,120+0.3:PadMenu,123+0.3:PadA";
        let (spans, left_out) = parse(text);
        assert_eq!(left_out, 0);
        assert_eq!(spans.len(), 9);
        assert_eq!(held_at(&spans, s(69.0)).sticks[1], Some((0.25, 0.0)));
        assert_eq!(held_at(&spans, s(74.0)).sticks[1], Some((-0.25, 0.0)));
        let drive = held_at(&spans, s(130.0));
        assert_eq!(drive.triggers[1], Some(1.0));
        assert_eq!(drive.buttons, LEFT_STICK);
        assert_eq!(drive.sticks[0], Some((0.0, 1.0)));
        assert_eq!(held_at(&spans, s(120.2)).buttons, MENU);
        assert_eq!(held_at(&spans, s(120.3)).buttons, 0);
        assert_eq!(last_end(&spans), s(1025.0));
    }

    #[test]
    fn sticks_held_at_once_add_up_within_one() {
        let (spans, _) = parse("0-1:LeftStickUp,0-1:LeftStickRight,0-1:LeftStickRight");
        assert_eq!(held_at(&spans, s(0.5)).sticks[0], Some((1.0, 1.0)));
        let (spans, _) = parse("0-1:LeftStickRight*0.5,0-1:LeftStickLeft*0.5");
        // Held at rest is still held (the pad's own stick does not show through).
        assert_eq!(held_at(&spans, s(0.5)).sticks[0], Some((0.0, 0.0)));
    }

    #[test]
    fn keys_go_through_the_stand_in_table() {
        let (spans, left_out) = parse("0:Esc,0:Tab,0:Back,0:Up,0:Q,0:H,0:Z,0:Space");
        // Space has no button on the stand-in pad.
        assert_eq!(left_out, 1);
        let h = held_at(&spans, s(0.1));
        assert_eq!(h.buttons, MENU | VIEW | B | UP | LEFT_SHOULDER | RIGHT_STICK);
        assert_eq!(h.triggers[0], Some(1.0));
    }
}
