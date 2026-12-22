//! `MUD_BENCH_RUN=<id>[,<warm-up s>[,<window s>]]` (off unless set): one run
//! of the fixed benchmark (`claude-tools/bench.ps1`) says what it is and
//! which frames count. Ported from Mudskipper's AMD engine (`bench.rs`,
//! 2026-12-19; lane bb2, 2026-12-22), its log lines and marks word for word,
//! as the test scripts grep them.
//!
//! Once in the world (the first second of 2,000 draws a frame or more) the
//! black box gets the setting `bench` (the id) and the meta `bench.id`;
//! after the warm-up (20 s by default) a mark `bench start <id>`, and after
//! the window (60 s by default) a mark `bench end <id>` and a flush, so the
//! session file holds the window when the script closes the game. The
//! report's benchmark section (`mudskipper report --json`, key `bench`)
//! measures the frames between the two marks. Unset: one load a frame.
//!
//! (The AMD engine's `MUD_START_AT` teleport wait and `MUD_ROUTE` window
//! are not in this engine: the window starts after the warm-up.)

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

/// What the switch asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Asked {
    pub(crate) id: String,
    pub(crate) warm_s: u64,
    pub(crate) window_s: u64,
}

/// `<id>[,<warm-up s>[,<window s>]]`: the id 1-40 of letters, digits,
/// `-`, `_`, `.`; the warm-up 0-600 s (20 by default), the window 5-1800 s
/// (60 by default). Pure.
pub(crate) fn parse(text: &str) -> Option<Asked> {
    let mut parts = text.split(',').map(str::trim);
    let id = parts.next()?;
    if id.is_empty() || id.len() > 40 || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)) {
        return None;
    }
    let mut number = |default: u64, range: std::ops::RangeInclusive<u64>| -> Option<u64> {
        match parts.next() {
            None | Some("") => Some(default),
            Some(s) => s.parse().ok().filter(|v| range.contains(v)),
        }
    };
    let warm_s = number(20, 0..=600)?;
    let window_s = number(60, 5..=1800)?;
    parts.next().is_none().then(|| Asked { id: id.to_owned(), warm_s, window_s })
}

fn asked() -> Option<&'static Asked> {
    static ASKED: OnceLock<Option<Asked>> = OnceLock::new();
    ASKED
        .get_or_init(|| {
            let value = std::env::var("MUD_BENCH_RUN").ok()?;
            let asked = parse(&value);
            match &asked {
                Some(a) => tracing::info!(id = %a.id, warm_s = a.warm_s, window_s = a.window_s, "MUD_BENCH_RUN: a benchmark run; its window is marked in the black box"),
                None => tracing::warn!(value = %value, "MUD_BENCH_RUN: not <id>[,<warm-up s>[,<window s>]]: no benchmark window"),
            }
            asked
        })
        .as_ref()
}

/// Where the run is: the last look at the draws (when, draws so far,
/// frame), when the world began, and when the window started.
struct State {
    look: Option<(Instant, u64, u64)>,
    world: Option<Instant>,
    started: Option<Instant>,
}

static STATE: Mutex<State> = Mutex::new(State { look: None, world: None, started: None });
static DONE: AtomicBool = AtomicBool::new(false);

/// What the window does at a look: `since_s` after the world began
/// (`None`: not in the world yet), `in_window_s` after the window started
/// (`None`: not started). Pure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Due {
    Wait,
    Start,
    End,
}

pub(crate) fn due(a: &Asked, since_s: Option<u64>, in_window_s: Option<u64>) -> Due {
    match (since_s, in_window_s) {
        (_, Some(w)) if w >= a.window_s => Due::End,
        (_, Some(_)) | (None, None) => Due::Wait,
        (Some(s), None) if s >= a.warm_s => Due::Start,
        (Some(_), None) => Due::Wait,
    }
}

/// Once a present (`crate::blackbox::frame`).
pub(crate) fn tick() {
    if DONE.load(Relaxed) {
        return;
    }
    let Some(a) = asked() else {
        DONE.store(true, Relaxed);
        return;
    };
    let mut s = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    let Some(world) = s.world else {
        let (drawn, frame) = (crate::draw::drawn(), crate::frame::current());
        match s.look {
            Some((at, was_drawn, was_frame)) if now.duration_since(at).as_secs_f64() >= 1.0 => {
                let frames = frame.saturating_sub(was_frame);
                if frames > 0 && drawn.saturating_sub(was_drawn) / frames >= 2_000 {
                    s.world = Some(now);
                    tracing::info!(id = %a.id, frame, "MUD_BENCH_RUN: in the world; the window starts after {} s", a.warm_s);
                    mudskipper_blackbox::setting("bench", &format!("{} (warm-up {} s, window {} s)", a.id, a.warm_s, a.window_s));
                    mudskipper_blackbox::set_meta("bench.id", &a.id);
                }
                s.look = Some((now, drawn, frame));
            }
            Some(_) => {}
            None => s.look = Some((now, drawn, frame)),
        }
        return;
    };
    let since = now.duration_since(world).as_secs();
    let in_window = s.started.map(|t| now.duration_since(t).as_secs());
    match due(a, Some(since), in_window) {
        Due::Wait => {}
        Due::Start => {
            s.started = Some(now);
            mudskipper_blackbox::mark(&format!("bench start {}", a.id), MARK_SOURCE);
            tracing::info!(id = %a.id, after_world_s = since, "MUD_BENCH_RUN: the window starts ({} s)", a.window_s);
        }
        Due::End => {
            DONE.store(true, Relaxed);
            mudskipper_blackbox::mark(&format!("bench end {}", a.id), MARK_SOURCE);
            tracing::info!(id = %a.id, "MUD_BENCH_RUN: the window ended; the black box is written (the game may close)");
            // (Not on the present's thread: a flush waits up to 2 s.)
            let _ = std::thread::Builder::new().name("mudskipper-bench-flush".into()).spawn(mudskipper_blackbox::flush);
        }
    }
}

/// The marks' producer code (the black box's `mark` source; F4's is 1).
const MARK_SOURCE: u64 = 3;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses() {
        assert_eq!(parse("stand"), Some(Asked { id: "stand".into(), warm_s: 20, window_s: 60 }));
        assert_eq!(parse("route-1,100,240"), Some(Asked { id: "route-1".into(), warm_s: 100, window_s: 240 }));
        assert_eq!(parse("a.b_c,0"), Some(Asked { id: "a.b_c".into(), warm_s: 0, window_s: 60 }));
        for bad in ["", "has space", "x,601", "x,10,4", "x,10,60,1", "x,-1", &"x".repeat(41)] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_window_starts_after_the_warm_up_and_ends_after_its_length() {
        let a = parse("t,20,60").unwrap();
        assert_eq!(due(&a, None, None), Due::Wait);
        assert_eq!(due(&a, Some(19), None), Due::Wait);
        assert_eq!(due(&a, Some(20), None), Due::Start);
        assert_eq!(due(&a, Some(50), Some(59)), Due::Wait);
        assert_eq!(due(&a, Some(80), Some(60)), Due::End);
    }
}
