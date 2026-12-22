//! Lane rw-title (2026-12-21): the title's wakes (event `title_wakes`, 390):
//! how long its threads stood ready after a title thread set what they
//! waited for, in its late hitches and a second at a time, by
//! `MUD_TITLE_BOOST`'s side.
//!
//! Why: in the user's drive 10 (2026-12-21) 114 of 317 hitches were the
//! title late, its threads waiting on each other (its busiest, a job worker,
//! idle at its queue's event 40 of 65 ms). Whether the chain of jobs to its
//! present was long, or its threads were woken and then stood ready behind
//! others on the fast cores (the title turns the wake boost off; ours run at
//! its priority there), the lines could not tell.

use super::{Severity, Verdict, View};
use crate::payload::unpack_u32x2;
use crate::schema::{EventKind, EventRec};

/// The hitch causes (`hitch_cause`'s `aux`) that are the title late.
const TITLE_LATE: [u16; 5] = [2, 3, 4, 5, 6];
/// The chain's share of the lateness from which the verdict warns.
pub const WARN_SHARE: f64 = 0.25;
/// Late hitches from which the verdict may warn.
const WARN_HITCHES: usize = 5;

/// One side of `MUD_TITLE_BOOST`: frames, wakes, late wakes, µs from the
/// sets, the chain's µs (a second's sums); title-late hitches.
#[derive(Clone, Copy, Default)]
struct Side {
    frames: u64,
    wakes: u64,
    late: u64,
    delay_us: u64,
    chain_us: u64,
    hitches: u64,
}

impl Side {
    fn text(&self, name: &str) -> String {
        let f = self.frames.max(1) as f64;
        format!(
            "{name}: {} frames, a frame {:.0} wakes ({:.2} 1 ms or more late), {:.2} ms from the sets, the present's chain {:.2} ms; \
             title-late hitches {} ({:.2} per 1,000 frames)",
            self.frames,
            self.wakes as f64 / f,
            self.late as f64 / f,
            self.delay_us as f64 / f / 1e3,
            self.chain_us as f64 / f / 1e3,
            self.hitches,
            self.hitches as f64 * 1e3 / f
        )
    }
}

/// One verdict where the wakes were sent: the chain's time standing ready
/// in the title-late hitches against their lateness, and each side of
/// `MUD_TITLE_BOOST` a frame.
pub fn title_wakes(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::TitleWakes).collect();
    if events.is_empty() {
        return Vec::new();
    }
    let mut sides = [Side::default(); 2];
    let (mut n, mut late_us, mut chain_us, mut delay_us, mut late_wakes, mut longest) = (0usize, 0u64, 0u64, 0u64, 0u64, 0u64);
    for e in &events {
        let side = &mut sides[usize::from(e.aux & 2 != 0)];
        let [wakes, late] = unpack_u32x2(e.p[0]);
        let [delay, most] = unpack_u32x2(e.p[1]);
        let [chain, _] = unpack_u32x2(e.p[2]);
        let [frames, lateness] = unpack_u32x2(e.p[3]);
        if e.aux & 1 == 0 {
            side.frames += frames;
            side.wakes += wakes;
            side.late += late;
            side.delay_us += delay;
            side.chain_us += chain;
            continue;
        }
        if !TITLE_LATE.contains(&(e.aux >> 4 & 0xf)) {
            continue;
        }
        side.hitches += 1;
        n += 1;
        late_us += lateness;
        chain_us += chain;
        delay_us += delay;
        late_wakes += late;
        longest = longest.max(most);
    }
    let share = if late_us == 0 { 0.0 } else { chain_us as f64 / late_us as f64 };
    let severity = if n >= WARN_HITCHES && share >= WARN_SHARE { Severity::Warning } else { Severity::Info };
    let mut v = Verdict::new(
        severity,
        format!(
            "the title's wakes: in {n} title-late hitches the present's chain stood {:.0} ms after its sets ({:.0} % of their {:.0} ms \
             late)",
            chain_us as f64 / 1e3,
            share * 100.0,
            late_us as f64 / 1e3
        ),
    );
    let both = sides[0].frames > 0 && sides[1].frames > 0;
    v.what = format!(
        "In those hitches all the title's threads were {:.0} ms from the sets in all, {late_wakes} wakes 1 ms or more late, the longest \
         {:.1} ms. By MUD_TITLE_BOOST: {}{}.",
        delay_us as f64 / 1e3,
        longest as f64 / 1e3,
        sides[0].text("off"),
        if sides[1].frames > 0 || sides[1].hitches > 0 { format!("; {}", sides[1].text("on")) } else { String::new() },
    );
    v.cause = if share >= WARN_SHARE {
        "the title's threads stand ready after what they wait for is set: on the fast cores behind threads of their priority \
         (ours among them), without the wake boost the title turns off"
            .into()
    } else {
        "the title's threads run soon after what they wait for is set: its lateness is the length of its own chain of work".into()
    };
    v.confidence = if both { 0.6 } else { 0.4 };
    if let (Some(a), Some(b)) = (events.first(), events.last()) {
        v.frames = (u64::from(a.frame), u64::from(b.frame));
        v.us = (a.us, b.us);
    }
    v.next.push("the recording's frame lines: \"the present's chain\" and \"the title's wakes\"; each hitch cause line ends with them".into());
    if !both {
        v.next.push("a city drive with MUD_AB=60,MUD_TITLE_BOOST: title-late hitches per 1,000 frames and the chain's ms by side".into());
    }
    v.key = "frame:title_wakes".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;
    use crate::payload::pack_u32x2;

    fn rec(us: u64, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id: us, us, frame: (us / 16_000) as u32, kind: EventKind::TitleWakes as u16, aux, p, ..Default::default() }
    }

    fn view(e: &[EventRec]) -> View<'_> {
        View { frames: &[], events: e, history: &[], source: Source::None, online: false }
    }

    #[test]
    fn the_chain_s_wait_in_late_hitches_is_weighed_against_their_lateness() {
        let hitch = |us: u64, cause: u16, boost: bool, chain_ms: u64, late_ms: u64| {
            rec(
                us,
                1 | u16::from(boost) << 1 | cause << 4,
                [pack_u32x2(500, 9), pack_u32x2(40_000, 6_000), pack_u32x2(chain_ms * 1000, 4), pack_u32x2(1, late_ms * 1000)],
            )
        };
        let second = |us: u64, boost: bool| {
            rec(us, u16::from(boost) << 1, [pack_u32x2(20_000, 40), pack_u32x2(200_000, 9_000), pack_u32x2(50_000, 200), pack_u32x2(50, 0)])
        };
        let mut e: Vec<EventRec> = (0..6).map(|i| hitch(1_000_000 + i, 6, false, 20, 60)).collect();
        // Not the title late: not counted.
        e.push(hitch(2_000_000, 0, false, 50, 0));
        e.push(second(3_000_000, false));
        e.push(second(4_000_000, true));
        let v = title_wakes(&view(&e));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("in 6 title-late hitches the present's chain stood 120 ms after its sets (33 % of their 360 ms late)"), "{}", v[0].title);
        assert!(v[0].what.contains("off: 50 frames, a frame 400 wakes (0.80 1 ms or more late), 4.00 ms from the sets, the present's chain 1.00 ms; title-late hitches 6 (120.00 per 1,000 frames); on: 50 frames"), "{}", v[0].what);
        assert_eq!(v[0].confidence, 0.6);
        // Short chains: Info.
        let e: Vec<EventRec> = (0..6).map(|i| hitch(1_000_000 + i, 6, true, 1, 60)).collect();
        let v = title_wakes(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].next.iter().any(|n| n.contains("MUD_AB=60,MUD_TITLE_BOOST")));
        assert!(title_wakes(&view(&[])).is_empty());
    }
}
