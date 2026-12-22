//! Lane rw-exact (2026-12-21): the costliest programs' legacy-product zero tests (0 times
//! anything is 0) left and dropped because every use takes a NaN as 0 (event
//! `shader_uses`, beside each `shader_lean`; `MUD_LEGACY_USES`, `MUD_SHADER_TIGHT` bit
//! 4194304).

use super::{Severity, Verdict, View};
use crate::schema::{EventKind, EventRec};

/// The programs named in the verdict, at most.
const SHOWN: usize = 8;

/// One Info verdict where the costliest programs' translations dropped legacy tests by
/// their uses: the tests left and dropped in all, and by program stage (each counted
/// once, the most dropped first).
pub fn shader_uses(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::ShaderUses).collect();
    // (name, stage) -> (bits, tests left, dropped by use, by one minimum); the last count kept.
    let mut by: Vec<(&str, u16, [u64; 4])> = Vec::new();
    for e in &events {
        let name = view.string(e.text_id()).unwrap_or("(name not kept)");
        match by.iter_mut().find(|b| b.0 == name && b.1 == e.aux) {
            Some(b) => b.2 = e.p,
            None => by.push((name, e.aux, e.p)),
        }
    }
    let (left, used): (u64, u64) = by.iter().fold((0, 0), |(x, y), b| (x + b.2[1], y + b.2[2]));
    if used == 0 {
        return Vec::new();
    }
    by.sort_by(|a, b| b.2[2].cmp(&a.2[2]).then_with(|| a.0.cmp(b.0)).then(a.1.cmp(&b.1)));
    let bits = by.iter().fold(0, |all, b| all | b.2[0]);
    let mut v = Verdict::new(
        Severity::Info,
        format!(
            "Legacy-product tests dropped by their uses (MUD_SHADER_TIGHT {bits}): {used} in the costliest programs, {left} left \
             ({:.0} % of them gone)",
            used as f64 * 100.0 / ((used + left).max(1) as f64)
        ),
    );
    let listed: Vec<String> = by
        .iter()
        .filter(|b| b.2[2] > 0)
        .take(SHOWN)
        .map(|(n, s, p)| format!("{n} {} {} dropped, {} left ({} by one minimum)", super::shader_lean::stage(*s), p[2], p[1], p[3]))
        .collect();
    v.what = format!("{} program stages counted: {}", by.len(), listed.join("; "));
    v.cause = "every use of these products takes a NaN as 0 (a saturation, a product, a maximum with a value never below 0, \
               a comparison of the same outcome): the host's product (a NaN for 0 times an infinity) gives the same outputs \
               as the legacy one; a count of our DXIL, not card time"
        .into();
    v.confidence = 0.5;
    if let (Some(a), Some(b)) = (events.first(), events.last()) {
        v.frames = (u64::from(a.frame), u64::from(b.frame));
        v.us = (a.us, b.us);
    }
    v.next.push(
        "A/B in separate launches (bench.ps1 -InLaunch MUD_SHADER_TIGHT=4313088 against 118784, warm-up first), \
         then the same-picture test"
            .into(),
    );
    v.key = "speed:shader_uses".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;

    fn rec(us: u64, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id: us, us, frame: (us / 16_000) as u32, kind: EventKind::ShaderUses as u16, aux, p, ..Default::default() }
    }

    fn view(e: &[EventRec]) -> View<'_> {
        View { frames: &[], events: e, history: &[], source: Source::None, online: false }
    }

    #[test]
    fn the_tests_dropped_by_use_are_listed_by_program_stage() {
        let e = [
            rec(1_000_000, 3, [4313088, 900, 100, 600]),
            rec(1_000_000, 2, [4313088, 200, 0, 50]),
            // Counted again: the last kept, not added.
            rec(2_000_000, 3, [4313088, 900, 100, 600]),
        ];
        let v = shader_uses(&view(&e));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("4313088): 100 in the costliest programs, 1100 left (8 % of them gone)"), "{}", v[0].title);
        assert!(v[0].what.starts_with("2 program stages counted: (name not kept) compute 100 dropped, 900 left"), "{}", v[0].what);
        // None dropped: no verdict.
        assert!(shader_uses(&view(&e[1..2])).is_empty());
    }
}
