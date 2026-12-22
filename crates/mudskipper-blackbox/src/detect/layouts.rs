//! Lane p4-lay-l3 (D06 L3, 2026-12-22): verdicts on the title's texture
//! layouts passed through (`MUD_TITLE_LAYOUTS`, port item G3-19; after
//! larp-more-better v0.8.1 (GPL-3.0) barriers, the model our NVIDIA engine
//! uses).
//!
//! - `layouts_integrity` (564), from event 683 (and 14 / 29 for a device
//!   lost): chains broken, legacy barriers on stated textures, pool
//!   members entered from UNDEFINED with no DISCARD, with the top 10 call
//!   sites; a hard error (Critical) with the switch at 1-3, a warning in
//!   dry ("would be"). A device lost while it recorded is linked to the
//!   last 681/682 lines and the device-removed data.
//! - `layout_assumptions` (565), from event 681: wrong start-layout
//!   assumptions over the session; warns above 1%.
//! - `layouts_gain` (566), from events 681 and 682: legacy moves left a
//!   frame against the 588 baseline, the prelude time, lists closed now;
//!   warns when legacy moves hit stated textures with the switch on (a
//!   site not yet bracketed).

use std::collections::BTreeMap;

use super::{Severity, Verdict, View};
use crate::payload::{unpack_u16x4, unpack_u32x2};
use crate::schema::{AUX_FRAMES, EventKind, EventRec};

/// Legacy moves a frame before the pass-through (swarm 4's measurement).
const BASELINE_MOVES: f64 = 588.0;
/// The share of wrong assumptions that warns.
const WRONG_SHARE: f64 = 0.01;
/// Mode codes (event 681 `mode`, 683 `kind`'s second half).
const MODE_DRY: u64 = 1;
const MODE_RECORDS: u64 = 2;

const FAULT_NAMES: [&str; 4] = ["over the cap", "chain broken", "legacy barrier on a stated texture", "pool member from UNDEFINED with no DISCARD"];

fn cite(v: &mut Verdict, events: &[&EventRec]) {
    if let (Some(first), Some(last)) = (events.first(), events.last()) {
        v.frames = (u64::from(first.frame), u64::from(last.frame));
        v.us = (first.us, last.us);
    }
    v.events = events.iter().take(8).map(|e| e.id).collect();
}

fn pct(part: u64, all: u64) -> f64 {
    if all == 0 { 0.0 } else { part as f64 * 100.0 / all as f64 }
}

/// The mode the run had, from its last 681 (0 when none).
fn mode_of(lines: &[&EventRec]) -> (u64, u64) {
    lines.last().map_or((0, 0), |e| {
        let [mode, stage, _, _] = unpack_u16x4(e.p[3]);
        (mode, stage)
    })
}

fn mode_words(mode: u64, stage: u64) -> String {
    match mode {
        MODE_DRY => "dry".into(),
        MODE_RECORDS => format!("stage {stage}"),
        _ => "off".into(),
    }
}

/// `layouts_integrity` (564).
pub fn layouts_integrity(view: &View<'_>) -> Vec<Verdict> {
    let lines: Vec<&EventRec> = view.events_of(EventKind::TitleLayouts).collect();
    let faults: Vec<&EventRec> = view.events_of(EventKind::TitleLayoutsFault).collect();
    if lines.is_empty() && faults.is_empty() {
        return Vec::new();
    }
    let (mut mode, stage) = mode_of(&lines);
    let mut by_kind = [0u64; 4];
    let mut sites: BTreeMap<String, (u64, u64)> = BTreeMap::new();
    for e in &faults {
        let [kind, m] = unpack_u32x2(e.p[0]);
        mode = mode.max(m);
        if kind == 0 {
            by_kind[0] += e.p[1];
            continue;
        }
        by_kind[(kind as usize).min(3)] += 1;
        let site = view.note(e.id).map_or_else(|| format!("site {:016x}", e.p[3]), str::to_string);
        let s = sites.entry(site).or_default();
        s.0 += 1;
        s.1 |= 1 << kind.min(3);
    }
    let recorded = mode == MODE_RECORDS;
    let mut out = Vec::new();

    // A device lost while the pass-through recorded (kind 4).
    let lost: Vec<&EventRec> = view.events_of(EventKind::DeviceLostContext).collect();
    if recorded && let Some(first) = lost.first() {
        let mut v = Verdict::new(
            Severity::Critical,
            format!("the device was lost with MUD_TITLE_LAYOUTS at {}: the passed-through layouts are the first suspect", mode_words(mode, stage)),
        );
        let before = |k: EventKind| view.events_of(k).filter(|e| e.us <= first.us).last().map(|e| e.id);
        let dred: Vec<u64> = view.events_of(EventKind::DeviceLostDred).map(|e| e.id).take(4).collect();
        v.what = format!(
            "last title_layouts line: {:?}, last title_layouts_lists line: {:?}; device-removed data (event 29): {}",
            before(EventKind::TitleLayouts),
            before(EventKind::TitleLayoutsLists),
            if dred.is_empty() { "none recorded".to_string() } else { format!("{dred:?}") }
        );
        v.cause = "a layout the card did not expect (a chain broken or a legacy barrier on a stated texture), or another cause the DRED page names".into();
        v.next.push("run again with MUD_TITLE_LAYOUTS=dry and read this detector's sites; MUD_TITLE_LAYOUTS=0 is the old path".into());
        v.confidence = 0.5;
        v.frames = (u64::from(first.frame), u64::from(first.frame));
        v.us = (first.us, first.us);
        v.events = vec![first.id];
        v.key = "barriers:layouts_integrity:lost".into();
        out.push(v);
    }

    let found: u64 = by_kind[1..].iter().sum();
    let would = if recorded { "" } else { "would be " };
    let mut v = if found + by_kind[0] == 0 {
        Verdict::new(
            Severity::Info,
            format!("title layouts at {}: 0 chains broken, 0 legacy barriers on stated textures, 0 pool members without DISCARD", mode_words(mode, stage)),
        )
    } else {
        let mut top: Vec<(&String, &(u64, u64))> = sites.iter().collect();
        top.sort_by(|a, b| b.1.0.cmp(&a.1.0).then(a.0.cmp(b.0)));
        let list: Vec<String> = top
            .iter()
            .take(10)
            .map(|(s, (n, kinds))| {
                let k: Vec<&str> = (1..4).filter(|i| kinds & (1 << i) != 0).map(|i| FAULT_NAMES[i]).collect();
                format!("{s} x{n} ({})", k.join(", "))
            })
            .collect();
        let mut v = Verdict::new(
            if recorded { Severity::Critical } else { Severity::Warning },
            format!(
                "title layouts at {}: {}{} chains broken, {} legacy barriers on stated textures, {} pool members from UNDEFINED with no DISCARD{}; \
                 sites: {}",
                mode_words(mode, stage),
                would,
                by_kind[1],
                by_kind[2],
                by_kind[3],
                if by_kind[0] > 0 { format!(" (+{} over the 64-a-second cap)", by_kind[0]) } else { String::new() },
                list.join("; ")
            ),
        );
        v.cause = if by_kind[2] > 0 {
            "a site of ours still moves a stated texture with a legacy barrier: bracket it, or keep that texture class tracked".into()
        } else {
            "the title's chain and the layouts the lists left disagree".into()
        };
        v.next.push("MUD_TITLE_LAYOUTS=0 is the old path; fix every site before the next stage".into());
        v
    };
    v.what = format!(
        "{} faults in {} lines; mode {}",
        found,
        faults.len(),
        mode_words(mode, stage)
    );
    v.confidence = 0.9;
    let mut cited: Vec<&EventRec> = faults.clone();
    if cited.is_empty() {
        cited = lines.clone();
    }
    cite(&mut v, &cited);
    v.key = "barriers:layouts_integrity".into();
    out.push(v);
    out
}

/// `layout_assumptions` (565).
pub fn layout_assumptions(view: &View<'_>) -> Vec<Verdict> {
    let lines: Vec<&EventRec> = view.events_of(EventKind::TitleLayouts).collect();
    let (mut made, mut wrong) = (0u64, 0u64);
    for e in &lines {
        let [m, w] = unpack_u32x2(e.p[2]);
        made += m;
        wrong += w;
    }
    if made == 0 {
        return Vec::new();
    }
    let bad = wrong as f64 > made as f64 * WRONG_SHARE;
    let mut v = Verdict::new(
        if bad { Severity::Warning } else { Severity::Info },
        format!(
            "start-layout assumptions: {wrong} of {made} wrong ({:.2}%){}",
            pct(wrong, made),
            if bad { ": above 1%, each costs a prelude and a tail barrier" } else { "" }
        ),
    );
    v.what = format!("lists that did not know a texture's start layout assumed the last recorded one {made} times; the submission check found {wrong} wrong");
    v.cause = if bad {
        "lists translated in parallel leave textures in layouts the next list does not expect".into()
    } else {
        "the assumptions hold: lists close when translation ends".into()
    };
    v.missing.push("the sites of the wrong assumptions are not recorded (only the counts)".into());
    v.confidence = 0.8;
    cite(&mut v, &lines);
    v.key = "barriers:layout_assumptions".into();
    vec![v]
}

/// `layouts_gain` (566).
pub fn layouts_gain(view: &View<'_>) -> Vec<Verdict> {
    let lines: Vec<&EventRec> = view.events_of(EventKind::TitleLayouts).collect();
    let lists: Vec<&EventRec> = view.events_of(EventKind::TitleLayoutsLists).collect();
    if lists.is_empty() {
        return Vec::new();
    }
    let (mode, stage) = mode_of(&lines);
    let mut s = [0u64; 6];
    let mut frames = 0u64;
    let mut alive = [0u64; 2];
    for e in &lists {
        let [now, at_submit] = unpack_u32x2(e.p[0]);
        let [left, on_stated] = unpack_u32x2(e.p[2]);
        let [stated, tracked, prelude10, _] = unpack_u16x4(e.p[3]);
        let pre: u64 = unpack_u16x4(e.p[1]).iter().sum();
        for (k, v) in [now, at_submit, left, on_stated, prelude10, pre].into_iter().enumerate() {
            s[k] += v;
        }
        alive = [stated, tracked];
        frames += u64::from(e.aux & AUX_FRAMES);
    }
    let [now, at_submit, left, on_stated, prelude10, pre] = s;
    let f = frames.max(1) as f64;
    let moves = left as f64 / f;
    let prelude_ms = prelude10 as f64 * 10.0 / 1000.0 / f;
    let warn = mode == MODE_RECORDS && on_stated > 0;
    let mut v = Verdict::new(
        if warn { Severity::Warning } else { Severity::Info },
        format!(
            "title layouts at {}: {:.1} legacy moves a frame (588 before), preludes {:.2} ms a frame of the submitting line, {:.1} lists closed now \
             and {:.1} at their submission a frame{}",
            mode_words(mode, stage),
            moves,
            prelude_ms,
            now as f64 / f,
            at_submit as f64 / f,
            if warn { format!("; {on_stated} legacy moves hit stated textures: a site is not yet bracketed") } else { String::new() }
        ),
    );
    v.what = format!(
        "over {frames} frames: legacy moves {:.0}% of the baseline, {pre} prelude lists made, {on_stated} legacy moves on stated textures; \
         {} stated and {} tracked textures alive at the end",
        moves * 100.0 / BASELINE_MOVES,
        alive[0],
        alive[1]
    );
    v.cause = if mode == MODE_DRY {
        "dry run: nothing changed, the counts say what stage 1-3 would do".into()
    } else {
        "the title's own layouts replace our legacy moves for stated textures".into()
    };
    v.next.push("call it a speed win when the submitting line drops 0.5 ms or more on the city route".into());
    v.confidence = 0.7;
    cite(&mut v, &lists);
    v.key = "barriers:layouts_gain".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;
    use crate::payload::{pack_u16x4, pack_u32x2};

    fn ev(id: u64, kind: EventKind, p: [u64; 4]) -> EventRec {
        EventRec { id, us: id * 1_000_000, frame: (id * 60) as u32, kind: kind as u16, aux: 60, p, ..Default::default() }
    }

    fn view<'a>(e: &'a [EventRec]) -> View<'a> {
        View { frames: &[], events: e, history: &[], source: Source::None, online: false }
    }

    fn line(id: u64, mode: u64, assumptions: [u64; 2]) -> EventRec {
        ev(id, EventKind::TitleLayouts, [pack_u32x2(1000, 10), pack_u16x4(5, 2, 2, 1), pack_u32x2(assumptions[0], assumptions[1]), pack_u16x4(mode, 1, 0, 0)])
    }

    fn fault(id: u64, kind: u64, mode: u64) -> EventRec {
        ev(id, EventKind::TitleLayoutsFault, [pack_u32x2(kind, mode), 7, pack_u32x2(3, 1), 0xabc])
    }

    #[test]
    fn nothing_without_events() {
        assert!(layouts_integrity(&view(&[])).is_empty());
        assert!(layout_assumptions(&view(&[])).is_empty());
        assert!(layouts_gain(&view(&[])).is_empty());
    }

    #[test]
    fn a_chain_break_is_a_hard_error_at_a_stage_and_a_warning_in_dry() {
        let e = [line(1, MODE_RECORDS, [0, 0]), fault(2, 1, MODE_RECORDS)];
        let v = layouts_integrity(&view(&e));
        assert_eq!((v.len(), v[0].severity), (1, Severity::Critical));
        assert!(v[0].title.contains("stage 1: 1 chains broken") && v[0].title.contains("site 0000000000000abc x1 (chain broken)"), "{}", v[0].title);
        let e = [line(1, MODE_DRY, [0, 0]), fault(2, 1, MODE_DRY), fault(3, 2, MODE_DRY)];
        let v = layouts_integrity(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("dry: would be 1 chains broken, 1 legacy barriers"), "{}", v[0].title);
        let v = layouts_integrity(&view(&[line(1, MODE_RECORDS, [0, 0])]));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("0 chains broken"), "{}", v[0].title);
    }

    #[test]
    fn a_device_lost_while_recording_is_linked() {
        let e = [line(1, MODE_RECORDS, [0, 0]), ev(2, EventKind::DeviceLostContext, [0; 4])];
        let v = layouts_integrity(&view(&e));
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].severity, Severity::Critical);
        assert!(v[0].what.contains("last title_layouts line: Some(1)"), "{}", v[0].what);
        let e = [line(1, MODE_DRY, [0, 0]), ev(2, EventKind::DeviceLostContext, [0; 4])];
        assert_eq!(layouts_integrity(&view(&e)).len(), 1, "dry records nothing: no link");
    }

    #[test]
    fn wrong_assumptions_above_one_percent_warn() {
        let v = layout_assumptions(&view(&[line(1, MODE_RECORDS, [100, 2])]));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("2 of 100 wrong (2.00%)"), "{}", v[0].title);
        let v = layout_assumptions(&view(&[line(1, MODE_RECORDS, [1000, 5])]));
        assert_eq!(v[0].severity, Severity::Info);
    }

    #[test]
    fn the_gain_reads_moves_against_the_baseline() {
        // 60 frames: 2400 legacy moves left (40 a frame), 6300 x 10 µs of preludes (1.05 ms a frame).
        let lists = ev(2, EventKind::TitleLayoutsLists, [pack_u32x2(600, 60), pack_u16x4(10, 0, 2, 3), pack_u32x2(2400, 0), pack_u16x4(300, 50, 6300, 0)]);
        let e = [line(1, MODE_RECORDS, [0, 0]), lists];
        let v = layouts_gain(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("40.0 legacy moves a frame (588 before), preludes 1.05 ms"), "{}", v[0].title);
        assert!(v[0].what.contains("7% of the baseline") && v[0].what.contains("300 stated and 50 tracked"), "{}", v[0].what);
        let mut hit = e;
        hit[1].p[2] = pack_u32x2(2400, 3);
        let v = layouts_gain(&view(&hit));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("3 legacy moves hit stated textures"), "{}", v[0].title);
    }
}
