//! The early present's flip-rule guard kept at our line (lane rw-early,
//! 2026-12-21): `MUD_PRESENT_EARLY_GATE`, event `early_gate` (420, about once
//! a second with the switch on or off).
//!
//! Off, the guard holds the title at its present of frame F until our card
//! has run F-1's present (drive 9: 7,645 of 16,616 city frames held, the card
//! idle 2.25 ms a frame). On, the title is let go and the line's next
//! submission given after that present waits for the same condition (a
//! gate). A gate that times out let the next frame reach the card's copies
//! before the card had run the frame before: the flip rule not kept, a
//! picture risk (ray tracing's instance lists, two in turn, are the known
//! reader of such memory: reflections that flicker or tear).

use super::{Severity, Verdict, View};
use crate::payload::unpack_u32x2;
use crate::schema::{EventKind, EventRec};

/// Sums of the events' values: let go past the guard, held by it, gates
/// passed at once, waited at, microseconds waited, timed out, not known.
fn sums(events: &[&EventRec]) -> [u64; 7] {
    let mut s = [0u64; 7];
    for e in events {
        let [go, held] = unpack_u32x2(e.p[0]);
        let [once, waited] = unpack_u32x2(e.p[1]);
        let [out, unknown] = unpack_u32x2(e.p[3]);
        for (i, v) in [go, held, once, waited, e.p[2], out, unknown].into_iter().enumerate() {
            s[i] += v;
        }
    }
    s
}

/// One verdict: what the guard held and what the gate let go, its waits at
/// the line and the gates that timed out (which must be none).
pub fn early_gate(view: &View<'_>) -> Vec<Verdict> {
    let seconds: Vec<&EventRec> = view.events_of(EventKind::EarlyGate).collect();
    let (Some(first), Some(last)) = (seconds.first(), seconds.last()) else {
        return Vec::new();
    };
    let on: Vec<&EventRec> = seconds.iter().copied().filter(|e| e.aux & 1 == 1).collect();
    let off: Vec<&EventRec> = seconds.iter().copied().filter(|e| e.aux & 1 == 0).collect();
    let stopped = seconds.iter().any(|e| e.aux & 2 == 2);
    let [go, held, once, waited, waited_us, out, unknown] = sums(&seconds);
    let [_, held_off, ..] = sums(&off);
    let per = |n: u64, s: usize| n as f64 / s.max(1) as f64;
    let severity = if out > 0 || stopped { Severity::Warning } else { Severity::Info };
    let mut v = Verdict::new(
        severity,
        format!(
            "early present's flip-rule guard: {:.1} releases a second let go past it at our line (gate on), {:.1} held at the title's present (gate off); {} gates timed out",
            per(go, on.len()),
            per(held_off, off.len()),
            out
        ),
    );
    v.what = format!(
        "{} seconds ({} with MUD_PRESENT_EARLY_GATE on): {go} releases let go past the guard, {held} held by it; gates passed at once {once}, waited at {waited} ({:.1} ms in all, {:.2} ms a wait), timed out {out}, not known {unknown}{}.",
        seconds.len(),
        on.len(),
        waited_us as f64 / 1000.0,
        waited_us as f64 / 1000.0 / (waited + out).max(1) as f64,
        if stopped { "; the gate stopped for the run after timeouts in a row" } else { "" }
    );
    v.cause = if out > 0 || stopped {
        "a gate's limit (100 ms) came before our card had run the frame before: the next frame's submission went to the card's copies before the flip rule allowed; look for flicker or tearing in ray-traced reflections around those seconds".into()
    } else if go > 0 {
        "the guard's condition (our card has run the frame before's present) was kept at our line; the title began its next frame without waiting for it".into()
    } else {
        "the guard held the title at its present until our card had run the frame before; the card can run dry meanwhile".into()
    };
    if held_off > 0 && on.is_empty() {
        v.next.push("Try MUD_PRESENT_EARLY_GATE=1 (or MUD_AB=45,MUD_PRESENT_EARLY_GATE) and compare the card's idle, the title's hold at its present and the 1% lows".into());
    }
    if out > 0 {
        v.next.push("Check the reflections in the flip-book at the seconds with timed-out gates".into());
    }
    v.confidence = 0.9;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.key = "early_gate".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;
    use crate::payload::pack_u32x2 as pk;

    fn ev(frame: u32, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id: u64::from(frame), us: u64::from(frame) * 16_000, frame, kind: EventKind::EarlyGate as u16, aux, p, ..Default::default() }
    }

    fn run(e: &[EventRec]) -> Vec<Verdict> {
        early_gate(&View { frames: &[], events: e, history: &[], source: Source::None, online: false })
    }

    #[test]
    fn quiet_without_events() {
        assert!(run(&[]).is_empty());
    }

    #[test]
    fn off_it_counts_the_held_releases_and_suggests_the_switch() {
        let v = run(&[ev(60, 0, [pk(0, 20), 0, 0, 0]), ev(120, 0, [pk(0, 22), 0, 0, 0])]);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("21.0 held"), "{}", v[0].title);
        assert!(v[0].next.iter().any(|n| n.contains("MUD_PRESENT_EARLY_GATE")));
    }

    #[test]
    fn on_it_says_the_gates_and_warns_on_a_timeout() {
        let v = run(&[ev(60, 1, [pk(20, 0), pk(15, 5), 6_000, 0])]);
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("20.0 releases a second let go"), "{}", v[0].title);
        assert!(v[0].what.contains("waited at 5 (6.0 ms in all, 1.20 ms a wait)"), "{}", v[0].what);
        assert!(v[0].next.is_empty());
        let v = run(&[ev(60, 1, [pk(20, 0), pk(15, 4), 106_000, pk(1, 0)])]);
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("1 gates timed out"));
        assert!(v[0].next.iter().any(|n| n.contains("reflections")));
        // Stopped for the run: a warning too.
        let v = run(&[ev(60, 3, [pk(20, 0), 0, 0, 0])]);
        assert_eq!(v[0].severity, Severity::Warning);
    }
}
