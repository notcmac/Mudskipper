//! Lane rw-lean (2026-12-20): what the translator's `MUD_SHADER_TIGHT` bits took off the
//! costliest programs (event `shader_lean`, one per stage when the recording's DXIL line
//! counts a program): their DXIL instructions without and with the bits.

use super::{Severity, Verdict, View};
use crate::schema::{EventKind, EventRec};

/// The programs named in the verdict, at most.
const SHOWN: usize = 8;

/// The stage names of the event's `aux`.
pub(super) fn stage(aux: u16) -> &'static str {
    match aux {
        1 => "vertex",
        2 => "pixel",
        3 => "compute",
        4 => "mesh",
        5 => "geometry",
        _ => "other",
    }
}

/// One Info verdict where the costliest programs were translated with tight bits: the
/// instructions they took off, by program and stage (each counted once), the largest
/// cut first.
pub fn shader_lean(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::ShaderLean).filter(|e| e.p[0] != 0 && e.p[1] != 0).collect();
    if events.is_empty() {
        return Vec::new();
    }
    // (name, stage) -> (bits, without, with, legacy tests by one minimum); the last count kept.
    let mut by: Vec<(&str, u16, [u64; 4])> = Vec::new();
    for e in &events {
        let name = view.string(e.text_id()).unwrap_or("(name not kept)");
        match by.iter_mut().find(|b| b.0 == name && b.1 == e.aux) {
            Some(b) => b.2 = e.p,
            None => by.push((name, e.aux, e.p)),
        }
    }
    let cut = |p: &[u64; 4]| p[1] as i64 - p[2] as i64;
    by.sort_by(|a, b| cut(&b.2).cmp(&cut(&a.2)).then_with(|| a.0.cmp(b.0)).then(a.1.cmp(&b.1)));
    let (without, with): (u64, u64) = by.iter().fold((0, 0), |(x, y), b| (x + b.2[1], y + b.2[2]));
    let bits = by.iter().fold(0, |all, b| all | b.2[0]);
    let mut v = Verdict::new(
        Severity::Info,
        format!(
            "MUD_SHADER_TIGHT {bits}: the costliest programs' DXIL {without} -> {with} instructions ({:+.1} %)",
            (with as f64 - without as f64) * 100.0 / (without.max(1) as f64)
        ),
    );
    let listed: Vec<String> = by
        .iter()
        .take(SHOWN)
        .map(|(n, s, p)| {
            let min = if p[3] > 0 { format!(", {} legacy tests by one minimum", p[3]) } else { String::new() };
            format!("{n} {} {} -> {}{min}", stage(*s), p[1], p[2])
        })
        .collect();
    v.what = format!("{} program stages counted: {}", by.len(), listed.join("; "));
    v.cause = "instruction counts of our translation before the driver's compiler: a cut is not card time by itself; \
               the A/B decides"
        .into();
    v.confidence = 0.5;
    if let (Some(a), Some(b)) = (events.first(), events.last()) {
        v.frames = (u64::from(a.frame), u64::from(b.frame));
        v.us = (a.us, b.us);
    }
    v.next.push(
        "A/B the bits in separate launches with costs forced (bench.ps1 -InLaunch MUD_SHADER_TIGHT=<bits>, warm-up first), \
         then the same-picture test"
            .into(),
    );
    v.key = "speed:shader_lean".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;

    fn rec(us: u64, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id: us, us, frame: (us / 16_000) as u32, kind: EventKind::ShaderLean as u16, aux, p, ..Default::default() }
    }

    fn view(e: &[EventRec]) -> View<'_> {
        View { frames: &[], events: e, history: &[], source: Source::None, online: false }
    }

    #[test]
    fn the_bits_cut_is_listed_by_program_stage() {
        let e = [
            rec(1_000_000, 3, [65536, 32292, 31000, 400]),
            rec(1_000_000, 4, [65536, 1224, 1224, 0]),
            rec(2_000_000, 2, [65536, 1426, 1400, 5]),
            // Counted again: the last kept, not added.
            rec(3_000_000, 3, [65536, 32292, 31000, 400]),
            // Without bits: not counted.
            rec(3_000_000, 1, [0, 0, 500, 0]),
        ];
        let v = shader_lean(&view(&e));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("MUD_SHADER_TIGHT 65536: the costliest programs' DXIL 34942 -> 33624"), "{}", v[0].title);
        assert!(v[0].what.starts_with("3 program stages counted: (name not kept) compute 32292 -> 31000, 400 legacy"), "{}", v[0].what);
        assert!(shader_lean(&view(&e[4..])).is_empty());
    }
}
