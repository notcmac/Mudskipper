//! In-run A/B phases (stage 8 of the 2026-12-08 rebuild, the design's
//! "switches flipped on and off in 20-30 s halves within one run"), with
//! the old engine's switch and meaning: `MUD_AB=<seconds>,<switch>[,..]`
//! (up to 8). Every so many seconds the next phase begins; switch number n
//! is on in the phases whose number has bit n, so all combinations come one
//! after another, again and again. Each phase's numbers go into the frame
//! log at its end (its first second left out). A switch named here does not
//! go by its own variable any more. Only switches read through [`flip`] at
//! use time can change this way.

use std::sync::{Mutex, OnceLock};
use std::time::Instant;

struct Asked {
    seconds: f32,
    switches: Vec<String>,
    began: Instant,
}

fn parse(text: &str) -> Option<(f32, Vec<String>)> {
    let mut parts = text.split(',').map(str::trim);
    let seconds = parts.next()?.parse::<f32>().ok().filter(|s| *s > 1.0)?;
    let switches: Vec<String> = parts.filter(|s| !s.is_empty()).map(str::to_string).collect();
    (!switches.is_empty() && switches.len() <= 8).then_some((seconds, switches))
}

fn asked() -> Option<&'static Asked> {
    static ASKED: OnceLock<Option<Asked>> = OnceLock::new();
    ASKED
        .get_or_init(|| {
            let (seconds, switches) = parse(&std::env::var("MUD_AB").ok()?)?;
            tracing::info!(seconds, ?switches, "A/B phases: the switches change every phase");
            Some(Asked { seconds, switches, began: Instant::now() })
        })
        .as_ref()
}

/// The phase `elapsed` seconds fall in, and the seconds into it.
fn phase_at(elapsed: f32, seconds: f32) -> (u32, f32) {
    let phase = (elapsed / seconds) as u32;
    (phase, elapsed - phase as f32 * seconds)
}

/// Switch number `bit` in `phase`.
fn on_in(phase: u32, bit: usize) -> bool {
    phase >> bit & 1 == 1
}

/// The value of switch `name` now: `normal` unless it is one of `MUD_AB`'s.
pub(crate) fn flip(name: &str, normal: bool) -> bool {
    let Some(asked) = asked() else { return normal };
    match asked.switches.iter().position(|s| s == name) {
        Some(bit) => on_in(phase_at(asked.began.elapsed().as_secs_f32(), asked.seconds).0, bit),
        None => normal,
    }
}

/// The running phase and its sums: frames, ms, card ms, frames over 22.2 ms.
static SUMS: Mutex<(u32, u64, f64, f64, u64)> = Mutex::new((0, 0, 0.0, 0.0, 0));

/// One frame into its phase's sums; a line when a phase ended.
pub(crate) fn frame(ms: f32, card_ms: f32) -> Option<String> {
    let asked = asked()?;
    let (phase, into) = phase_at(asked.began.elapsed().as_secs_f32(), asked.seconds);
    let mut sums = SUMS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut line = None;
    if sums.0 != phase {
        let (ended, n, total, card, slow) = *sums;
        if n > 0 {
            let values: Vec<String> = asked.switches.iter().enumerate().map(|(bit, s)| format!("{s}={}", u8::from(on_in(ended, bit)))).collect();
            line = Some(format!(
                "AB phase {ended} ({}): {n} frames, {:.1} fps, card {:.2} ms, over 22.2 ms {slow}",
                values.join(" "),
                1000.0 * n as f64 / total.max(1e-3),
                card / n as f64
            ));
        }
        *sums = (phase, 0, 0.0, 0.0, 0);
    }
    if into >= 1.0 {
        sums.1 += 1;
        sums.2 += f64::from(ms);
        sums.3 += f64::from(card_ms);
        sums.4 += u64::from(ms > 1000.0 / 45.0);
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_old_engines_form_is_read() {
        assert_eq!(parse("25,MUD_STAGING_RING"), Some((25.0, vec!["MUD_STAGING_RING".to_owned()])));
        assert_eq!(parse("20, A ,B").map(|p| p.1.len()), Some(2));
        assert_eq!(parse("MUD_STAGING_RING"), None);
        assert_eq!(parse("25"), None);
    }

    #[test]
    fn phases_give_every_combination() {
        assert_eq!(phase_at(0.0, 25.0).0, 0);
        assert_eq!(phase_at(25.5, 25.0), (1, 0.5));
        let combos: Vec<(bool, bool)> = (0..4).map(|p| (on_in(p, 0), on_in(p, 1))).collect();
        assert_eq!(combos, [(false, false), (true, false), (false, true), (true, true)]);
    }

    #[test]
    fn a_switch_not_named_keeps_its_value() {
        assert!(flip("NOT_A_SWITCH_UNDER_AB", true));
        assert!(!flip("NOT_A_SWITCH_UNDER_AB", false));
    }
}
