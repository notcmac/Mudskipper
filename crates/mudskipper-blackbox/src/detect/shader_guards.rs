//! Lane rw-spill (2026-12-20): the selects the console's EXEC masking leaves in the
//! costliest programs (event `shader_guards`, one per stage when the recording's DXIL line
//! counts a program). A VGPR written under a lane guard keeps its old value in the lanes
//! outside it, `select(guard, new, old)`: both values live until then, which is what the
//! card's compiler holds registers for. `MUD_SHADER_TIGHT` bit 32 takes out the selects no
//! lane outside reads (and the waterfall loops' iteration counters), bit 131072 follows
//! that proof through joins as well.

use super::{Severity, Verdict, View};
use crate::schema::{EventKind, EventRec};

/// The programs named in the verdict, at most.
const SHOWN: usize = 8;
/// `MUD_SHADER_TIGHT`'s control-flow bit (the translator's `TIGHT_FLOW`).
const FLOW: u64 = 32;
/// `MUD_SHADER_TIGHT`'s guard proof through joins (the translator's `TIGHT_GUARD_JOINS`).
const JOINS: u64 = 131_072;

/// The stage names of the event's `aux` (as `shader_lean`'s).
fn stage(aux: u16) -> &'static str {
    match aux {
        1 => "vertex",
        2 => "pixel",
        3 => "compute",
        4 => "mesh",
        5 => "geometry",
        _ => "other",
    }
}

/// One Info verdict where the costliest programs were counted: the guard selects and loop
/// counters left in them, the most first, and which of the bits that cut them were on.
pub fn shader_guards(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::ShaderGuards).filter(|e| e.p[3] != 0).collect();
    if events.is_empty() {
        return Vec::new();
    }
    // (name, stage) -> (bits, guard selects, loop counters, instructions); the last count kept.
    let mut by: Vec<(&str, u16, [u64; 4])> = Vec::new();
    for e in &events {
        let name = view.string(e.text_id()).unwrap_or("(name not kept)");
        match by.iter_mut().find(|b| b.0 == name && b.1 == e.aux) {
            Some(b) => b.2 = e.p,
            None => by.push((name, e.aux, e.p)),
        }
    }
    by.sort_by(|a, b| b.2[1].cmp(&a.2[1]).then_with(|| a.0.cmp(b.0)).then(a.1.cmp(&b.1)));
    let (selects, counters, total) = by.iter().fold((0, 0, 0), |(s, c, t), b| (s + b.2[1], c + b.2[2], t + b.2[3]));
    let bits = by.iter().fold(0, |all, b| all | b.2[0]);
    let mut v = Verdict::new(
        Severity::Info,
        format!(
            "MUD_SHADER_TIGHT {bits}: the costliest programs keep {selects} guard selects and {counters} loop counters \
             in {total} DXIL instructions ({:.1} %)",
            (selects + counters) as f64 * 100.0 / total.max(1) as f64
        ),
    );
    let listed: Vec<String> = by
        .iter()
        .take(SHOWN)
        .map(|(n, s, p)| format!("{n} {} {} selects, {} counters of {}", stage(*s), p[1], p[2], p[3]))
        .collect();
    v.what = format!("{} program stages counted: {}", by.len(), listed.join("; "));
    v.cause = "each guard select keeps a register's old value live past the guard (both values held): the card's \
               compiler holds registers for them; counts before that compiler, not card time"
        .into();
    v.confidence = 0.5;
    if let (Some(a), Some(b)) = (events.first(), events.last()) {
        v.frames = (u64::from(a.frame), u64::from(b.frame));
        v.us = (a.us, b.us);
    }
    let next = if bits & FLOW == 0 {
        format!(
            "bit 32 is off: A/B MUD_SHADER_TIGHT={} (32 and 131072 added, both exact) in separate launches with costs forced",
            bits | FLOW | JOINS
        )
    } else if bits & JOINS == 0 {
        format!("bit 131072 is off: A/B MUD_SHADER_TIGHT={} (the proof through joins, exact)", bits | JOINS)
    } else {
        "both bits on: what is left is read outside its guard, through a loop's join or by memory; RGA (gfx1100) \
         tells VGPRs and spills per program"
            .into()
    };
    v.next.push(next);
    v.key = "speed:shader_guards".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;

    fn rec(us: u64, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id: us, us, frame: (us / 16_000) as u32, kind: EventKind::ShaderGuards as u16, aux, p, ..Default::default() }
    }

    fn view(e: &[EventRec]) -> View<'_> {
        View { frames: &[], events: e, history: &[], source: Source::None, online: false }
    }

    #[test]
    fn the_guard_selects_left_are_listed_by_program_stage() {
        let e = [
            rec(1_000_000, 3, [118_784, 900, 50, 30_000]),
            rec(1_000_000, 4, [118_784, 10, 0, 1_000]),
            // Counted again: the last kept, not added.
            rec(2_000_000, 3, [118_784, 900, 50, 30_000]),
            // Nothing counted.
            rec(3_000_000, 2, [118_784, 0, 0, 0]),
        ];
        let v = shader_guards(&view(&e));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.starts_with("MUD_SHADER_TIGHT 118784: the costliest programs keep 910 guard selects and 50 loop"), "{}", v[0].title);
        assert!(v[0].what.starts_with("2 program stages counted: (name not kept) compute 900 selects, 50 counters"), "{}", v[0].what);
        assert!(v[0].next[0].contains("MUD_SHADER_TIGHT=249888"), "{:?}", v[0].next);
        let on = [rec(1_000_000, 3, [118_784 | FLOW, 400, 0, 29_000])];
        assert!(shader_guards(&view(&on))[0].next[0].contains("MUD_SHADER_TIGHT=249888"));
        assert!(shader_guards(&view(&e[3..])).is_empty());
    }
}
