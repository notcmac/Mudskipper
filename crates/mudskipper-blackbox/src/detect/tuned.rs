//! Step 3 lane s3-shaders (2026-12-21): what the translator did to programs
//! in this run. (Detector `shader_tuned`, 360, went with `MUD_SHADER_TUNED`
//! on 2026-12-21.)
//!
//! - `phi_table` (361): the chains of tests folded into selects by
//!   `MUD_SHADER_PHI_TABLE` in this run's translations (event `phi_table`,
//!   472).
//! - `join_tree` (390): the wide joins made trees of two-way joins by
//!   `MUD_SHADER_JOIN_TREE` in this run's translations (event `join_tree`, 500).

use super::{Severity, Verdict, View};
use crate::schema::EventKind;

/// `MUD_SHADER_PHI_TABLE` (event `phi_table`, 472): the programs translated in this
/// run whose chains of tests were folded into selects. Info; nothing when no
/// translation folded one (the switch off, or every program from the cache).
pub fn phi_table(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<_> = view.events_of(EventKind::PhiTable).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else { return Vec::new() };
    let chains: u64 = events.iter().map(|e| e.p[1]).sum();
    let stage = |k: u64| events.iter().filter(|e| e.p[2] == k).count();
    let mut most: Vec<_> = events.iter().map(|e| (e.p[1], e.p[0])).collect();
    most.sort_unstable_by(|a, b| b.cmp(a));
    let top: Vec<String> = most.iter().take(5).map(|(n, h)| format!("{h:016x} ({n})")).collect();
    let mut v = Verdict::new(
        Severity::Info,
        format!("chains of tests folded into selects: {chains} in {} programs translated this run", events.len()),
    );
    v.what = format!(
        "MUD_SHADER_PHI_TABLE: {} programs translated in this run (cache hits are not counted) had {chains} chains of equality \
         tests into one join folded into compares and selects: {} compute, {} pixel, {} vertex, {} mesh. The most: {}.",
        events.len(),
        stage(1),
        stage(2),
        stage(3),
        stage(4),
        top.join(", ")
    );
    v.cause = "the console's compiler writes a switch as compares and branches; AMD's compiler kept every block and carried \
               each joined value through them in vector registers"
        .into();
    v.next.push("judge it by the card's time of the programs named (MUD_SHADER_COSTS=1), launches with and without".into());
    v.confidence = 0.5;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.key = "speed:phi_table".into();
    vec![v]
}

/// `MUD_SHADER_JOIN_TREE` (event `join_tree`, 500): the programs translated in this run
/// whose wide joins were made trees of two-way joins. Info; nothing when no translation
/// split one (the switch off, or every program from the cache).
pub fn join_tree(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<_> = view.events_of(EventKind::JoinTree).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else { return Vec::new() };
    let joins: u64 = events.iter().map(|e| e.p[1]).sum();
    let widest = events.iter().map(|e| e.p[2]).max().unwrap_or(0);
    let stage = |k: u64| events.iter().filter(|e| e.p[3] == k).count();
    let mut most: Vec<_> = events.iter().map(|e| (e.p[2], e.p[1], e.p[0])).collect();
    most.sort_unstable_by(|a, b| b.cmp(a));
    let top: Vec<String> = most.iter().take(5).map(|(w, n, h)| format!("{h:016x} ({n} joins, widest {w})")).collect();
    let mut v = Verdict::new(
        Severity::Info,
        format!("wide joins made trees: {joins} in {} programs translated this run, the widest {widest} ways", events.len()),
    );
    v.what = format!(
        "MUD_SHADER_JOIN_TREE: {} programs translated in this run (cache hits are not counted) had {joins} joins of more than \
         MUD_SHADER_JOIN_TREE_MIN ways in split into trees of two-way joins: {} compute, {} pixel, {} vertex, {} mesh. The widest: {}.",
        events.len(),
        stage(1),
        stage(2),
        stage(3),
        stage(4),
        top.join(", ")
    );
    v.cause = "AMD's compiler restructures a join of many ways with a block on each way that copies every live value, \
               read back from vector registers lane by lane"
        .into();
    v.next.push("judge it by the card's time of the programs named (MUD_SHADER_COSTS=1), launches with and without".into());
    v.confidence = 0.5;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.key = "speed:join_tree".into();
    vec![v]
}

/// `class_short` (471, lane b-fix1, 2026-12-22): from event `class_short`
/// (581), the `v_cmp_class` tests of the programs translated this run: those
/// of a constant mask lowered to one to three integer operations, those of a
/// constant mask the generic classifier (about twenty operations) still
/// takes (two runs of classes or more), and those of a mask in a register.
pub fn class_short(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<_> = view.events_of(EventKind::ClassShort).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else { return Vec::new() };
    let short: u64 = events.iter().map(|e| e.p[1]).sum();
    let constant: u64 = events.iter().map(|e| e.p[2] & 0xFFFF_FFFF).sum();
    let variable: u64 = events.iter().map(|e| e.p[2] >> 32).sum();
    let mut most: Vec<_> = events.iter().map(|e| (e.p[2] & 0xFFFF_FFFF, e.p[0])).filter(|m| m.0 > 0).collect();
    most.sort_unstable_by(|a, b| b.cmp(a));
    let top: Vec<String> = most.iter().take(5).map(|(n, h)| format!("{h:016x} ({n})")).collect();
    let mut v = Verdict::new(
        Severity::Info,
        format!(
            "class tests: {short} of a constant mask lowered short, {constant} of a constant mask generic, {variable} of a mask \
             in a register, in {} programs translated this run",
            events.len()
        ),
    );
    v.what = format!(
        "v_cmp_class of a constant mask whose classes are one run of a float's bits is one to three integer operations (the \
         bits as they are, with the sign cleared, or shifted out), exact, in place of the generic classifier's twenty-odd. \
         Cache hits are not counted. These are tests in the code as translated, not time on the card: a test in a program \
         that seldom runs counts as one in the hottest pass.{}{}",
        if view.switch("MUD_SHADER_CLASS_SHORT").is_some_and(|v| crate::says_off(&v)) {
            " MUD_SHADER_CLASS_SHORT=0 in this run: every test went to the generic classifier."
        } else {
            ""
        },
        if top.is_empty() { String::new() } else { format!(" Constant masks left generic the most: {}.", top.join(", ")) }
    );
    v.cause = "the translator's class tests as lowered".into();
    if constant > short {
        v.next.push("the masks left generic: a two-run form (an or of two short tests) would take them".into());
    }
    v.next.push(
        "its gain on the card is not shown by these counts: a launch with MUD_SHADER_CLASS_SHORT=0 against one without (the \
         cache keeps both sets), at one spot, or the profiler's times of the programs with short tests"
            .into(),
    );
    v.confidence = 0.6;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.key = "speed:class_short".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;
    use crate::schema::EventRec;

    fn ev(k: u64, kind: EventKind, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec {
            id: k + 1,
            us: k * 1_000_000,
            frame: (k * 60) as u32,
            kind: kind as u16,
            aux,
            p,
            ..Default::default()
        }
    }

    fn view(e: &[EventRec]) -> View<'_> {
        View {
            frames: &[],
            events: e,
            history: &[],
            source: Source::None,
            online: false,
        }
    }

    #[test]
    fn counts_the_folded_chains() {
        assert!(phi_table(&view(&[])).is_empty());
        let e = [ev(0, EventKind::PhiTable, 0, [0x39f0, 30, 1, 0]), ev(1, EventKind::PhiTable, 0, [0x60aa, 2, 2, 0])];
        let v = phi_table(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("32 in 2 programs"), "{}", v[0].title);
        assert!(v[0].what.contains("1 compute, 1 pixel") && v[0].what.contains("00000000000039f0 (30)"), "{}", v[0].what);
    }

    #[test]
    fn counts_the_split_joins() {
        assert!(join_tree(&view(&[])).is_empty());
        let e = [ev(0, EventKind::JoinTree, 0, [0x39f0, 11, 222, 1]), ev(1, EventKind::JoinTree, 0, [0x60aa, 1, 70, 2])];
        let v = join_tree(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("12 in 2 programs") && v[0].title.contains("widest 222"), "{}", v[0].title);
        assert!(v[0].what.contains("1 compute, 1 pixel") && v[0].what.contains("00000000000039f0 (11 joins, widest 222)"), "{}", v[0].what);
    }

    #[test]
    fn counts_the_class_tests() {
        assert!(class_short(&view(&[])).is_empty());
        let e = [
            ev(0, EventKind::ClassShort, 0, [0x39f0, 7, 2 | 1 << 32, 2]),
            ev(1, EventKind::ClassShort, 0, [0x60aa, 3, 0, 1]),
        ];
        let v = class_short(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(
            v[0].title.contains("10 of a constant mask lowered short, 2 of a constant mask generic, 1 of a mask in a register, in 2 programs"),
            "{}",
            v[0].title
        );
        assert!(v[0].what.contains("00000000000039f0 (2)") && !v[0].what.contains("60aa"), "{}", v[0].what);
        assert!(v[0].next.iter().all(|n| !n.contains("two-run")), "more short than generic");
        assert!(v[0].what.contains("not time on the card"), "{}", v[0].what);
        assert_eq!(v[0].next.iter().filter(|n| n.contains("MUD_SHADER_CLASS_SHORT=0")).count(), 1, "how its gain is weighed");
    }
}
