//! Ray tracing's stand-ins and skips (2026-12-18, schema 3):
//! - [`stand_in_with_rt`]: a stand-in for ray-traced light ran
//!   (`stand_in_ran`) on a frame with ray tracing on (`rt_parts`): the picture
//!   mixes the stand-in's light with the traced one, or the traced one was
//!   replaced;
//! - [`skips`]: replaced RT dispatches skipped, by reason (`rt_skip_*`).

use super::{Severity, Step, Verdict, View};
use crate::schema::{Col, FrameRec, flags, standin_ran};

/// [`standin_ran`] bits in words.
pub const STAND_INS: [(u64, &str); 5] = [
    (standin_ran::LIGHT, "indirect light"),
    (standin_ran::REFLECT, "reflections"),
    (standin_ran::LARP, "interior light"),
    (standin_ran::MARCH, "particle depth march"),
    (standin_ran::KEPT, "traced light kept"),
];

/// The skip columns by reason, in words.
pub const SKIPS: [(Col, &str); 6] = [
    (Col::RtSkipUnreplaced, "no replacement for the program"),
    (Col::RtSkipNoBuilds, "the builds do not answer the title's builder"),
    (Col::RtSkipUnbuilt, "every structure it traces unbuilt (MUD_RT_SKIP_UNTIL_BUILT)"),
    (Col::RtSkipAsked, "asked (MUD_RT_DISPATCH_SKIP)"),
    (Col::RtSkipPending, "a top level not built yet (MUD_RT_DROP_UNBUILT)"),
    (Col::RtSkipOther, "no pool, lists, buffers or heap layout"),
];

fn game(f: &FrameRec) -> bool {
    f.get(Col::Flags) & (flags::LOADING | flags::GENERATED | flags::OUR_MENU) == 0
}

/// Bits in words ("indirect light, reflections"; unknown bits by number).
pub fn stand_in_names(bits: u64) -> String {
    let mut v: Vec<String> = STAND_INS.iter().filter(|(b, _)| bits & b != 0).map(|(_, n)| (*n).to_string()).collect();
    let known = STAND_INS.iter().fold(0, |a, (b, _)| a | b);
    if bits & !known != 0 {
        v.push(format!("bits {:#x}", bits & !known));
    }
    v.join(", ")
}

/// Stand-ins that ran with ray tracing on.
pub fn stand_in_with_rt(view: &View<'_>) -> Vec<Verdict> {
    let hits: Vec<&FrameRec> =
        view.frames.iter().filter(|f| game(f) && f.get(Col::StandInRan) != 0 && f.get(Col::RtParts) != 0).collect();
    let (Some(a), Some(b)) = (hits.first(), hits.last()) else { return Vec::new() };
    let bits = hits.iter().fold(0, |acc, f| acc | f.get(Col::StandInRan));
    let rt_frames = view.frames.iter().filter(|f| game(f) && f.get(Col::RtParts) != 0).count();
    let mut v = Verdict::new(Severity::Warning, format!("A stand-in ran with ray tracing on in {} frames", hits.len()));
    v.what = format!(
        "{} of {rt_frames} game frames with ray tracing on also ran a stand-in for its light: {} (stand_in_ran bits {bits:#x}).",
        hits.len(),
        stand_in_names(bits)
    );
    v.cause = "a stand-in meant for when ray tracing is off (or its builder rests) ran beside the traced light".into();
    v.confidence = 0.8;
    v.frames = (a.frame(), b.frame());
    v.us = (a.time_us(), b.time_us());
    v.steps.push(Step {
        us: a.time_us(),
        frame: a.frame(),
        text: format!("first: {} with rt_parts {:#x}", stand_in_names(a.get(Col::StandInRan)), a.get(Col::RtParts)),
    });
    v.next.push("Check the stand-in switches (MUD_AMBIENT, MUD_REFLECT_STANDIN) against the RT parts on in this run".into());
    v.key = "rt:stand_in_with_rt".into();
    vec![v]
}

/// Replaced RT dispatches skipped, by reason.
pub fn skips(view: &View<'_>) -> Vec<Verdict> {
    let sums: Vec<(Col, &str, u64)> = SKIPS.iter().map(|(c, n)| (*c, *n, view.frames.iter().map(|f| f.get(*c)).sum())).collect();
    let total: u64 = sums.iter().map(|x| x.2).sum();
    if total == 0 {
        return Vec::new();
    }
    let run: u64 = view.frames.iter().map(|f| f.get(Col::RtDispatchRun)).sum();
    let warn = total * 10 > run + total;
    let mut v = Verdict::new(
        if warn { Severity::Warning } else { Severity::Info },
        format!("{total} replaced ray-tracing dispatches skipped ({run} ran)"),
    );
    let list: Vec<String> = sums.iter().filter(|x| x.2 > 0).map(|(c, n, s)| format!("{s} {n} ({})", c.name())).collect();
    v.what = format!("Skipped by reason: {}.", list.join("; "));
    v.cause = sums.iter().max_by_key(|x| x.2).map_or_else(String::new, |(_, n, _)| format!("mostly: {n}"));
    v.confidence = 0.9;
    let any = |f: &&FrameRec| SKIPS.iter().any(|(c, _)| f.get(*c) > 0);
    if let (Some(a), Some(b)) = (view.frames.iter().find(any), view.frames.iter().rev().find(any)) {
        v.frames = (a.frame(), b.frame());
        v.us = (a.time_us(), b.time_us());
    }
    v.key = "rt:skips".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;

    fn view(f: &[FrameRec]) -> View<'_> {
        View { frames: f, events: &[], history: &[], source: Source::None, online: false }
    }

    fn frames(n: u64) -> Vec<FrameRec> {
        (0..n)
            .map(|i| {
                let mut f = FrameRec::ZERO;
                f.set(Col::Frame, i);
                f.set(Col::TimeUs, i * 16_000);
                f.set(Col::FrameUs, 16_000);
                f
            })
            .collect()
    }

    #[test]
    fn stand_ins_with_rt_on_are_named() {
        let mut f = frames(20);
        assert!(stand_in_with_rt(&view(&f)).is_empty());
        for x in &mut f[5..10] {
            x.set(Col::RtParts, 3);
        }
        f[3].set(Col::StandInRan, standin_ran::LIGHT); // RT off: fine
        f[6].set(Col::StandInRan, standin_ran::LIGHT);
        f[8].set(Col::StandInRan, standin_ran::REFLECT | 1 << 9);
        let v = stand_in_with_rt(&view(&f));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].frames, (6, 8));
        assert!(v[0].title.contains("in 2 frames"), "{}", v[0].title);
        assert!(v[0].what.contains("2 of 5 game frames") && v[0].what.contains("indirect light, reflections, bits 0x200"), "{}", v[0].what);
    }

    #[test]
    fn skips_by_reason() {
        let mut f = frames(10);
        assert!(skips(&view(&f)).is_empty());
        f[2].set(Col::RtDispatchRun, 100);
        f[2].set(Col::RtSkipUnbuilt, 4);
        f[7].set(Col::RtSkipAsked, 1);
        let v = skips(&view(&f));
        assert_eq!((v.len(), v[0].severity), (1, Severity::Info));
        assert!(v[0].what.contains("4 every structure it traces unbuilt") && v[0].what.contains("1 asked"), "{}", v[0].what);
        assert_eq!(v[0].frames, (2, 7));
    }
}
