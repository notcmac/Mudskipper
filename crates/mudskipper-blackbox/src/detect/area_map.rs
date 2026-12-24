//! The learning plan's A3 and A4 (2026-12-23): the CMAC engine's area map and loading ahead.
//!
//! - Detector 899 `area_map` ([`area_map`]), from event 899 `area_learned` (each save and the
//!   run's end): the map filling (info); warnings when the camera reached the map nowhere, when
//!   requests came faster than the ring drains, or when most requests came while the place was
//!   unsettled.
//! - The loading ahead's verdicts ([`prefetch`]), part of detector 898 `library_learning`, from
//!   900 `prefetch_minute`, 902 `prefetch_more` and 906 `prefetch_state`: guessing wrong, never
//!   runs (starved), too late, the hit rate run by run ("faster each time"), and why it was off.
//!
//! Counts only: the events carry no position, cell id, key or file name.

use super::{Severity, Verdict, View};
use crate::payload::learning::{AreaLearned, PREFETCH_PAUSES, PREFETCH_WHY, PrefetchMinute, PrefetchMore, PrefetchState};
use crate::schema::EventKind;

/// Waste over this share (‰) of what was read ahead, with at least [`WASTE_MIN_MIB`] read, is
/// guessing wrong.
pub const WASTE_PERMILLE: u64 = 500;
pub const WASTE_MIN_MIB: u64 = 256;
/// Pauses for a waiting game read or short memory over this share (‰) of the ticks with a
/// camera: starved.
pub const STARVED_PERMILLE: u64 = 800;
/// Raced reads over this share (‰) of warm hits: too late.
pub const LATE_PERMILLE: u64 = 100;

/// Detector 899: the area map.
pub fn area_map(view: &View<'_>) -> Vec<Verdict> {
    let mut out = Vec::new();
    let events: Vec<_> = view.events_of(EventKind::AreaLearned).collect();
    let Some(last) = events.last() else { return out };
    let a = AreaLearned::of(last);
    let first = AreaLearned::of(events[0]);
    let mut v = Verdict::new(
        Severity::Info,
        format!("area map: {} cells, {} keys, {} KiB; {} cells visited this run", a.cells, a.keys, a.file_kib, a.visited),
    );
    v.what = format!(
        "From {} cells and {} keys at the first save to {} and {}; {} requests placed, {} moves between cells, {} \
         next-cell links known{}{}.",
        first.cells,
        first.keys,
        a.cells,
        a.keys,
        a.placed,
        a.moves,
        a.links,
        if a.loaded { "; loaded from the last runs" } else { "; started fresh" },
        if a.decayed { "; aged once this run" } else { "" }
    );
    v.cause = "CMAC_LIBRARY on: the streaming requests learned by where the camera was".into();
    v.confidence = 0.9;
    v.frames = (u64::from(events[0].frame), u64::from(last.frame));
    v.us = (events[0].us, last.us);
    v.events.push(last.id);
    v.key = "learning:area".into();
    out.push(v);
    let mut warn = |key: &str, title: String, what: &str, cause: &str, next: &str| {
        let mut w = Verdict::new(Severity::Warning, title);
        w.what = what.into();
        w.cause = cause.into();
        w.confidence = 0.7;
        w.frames = (u64::from(last.frame), u64::from(last.frame));
        w.us = (last.us, last.us);
        w.events.push(last.id);
        w.next.push(next.into());
        w.key = format!("learning:area:{key}");
        out.push(w);
    };
    if a.last && a.visited == 0 && a.placed == 0 {
        warn(
            "nowhere",
            "the camera reached the area map nowhere".into(),
            "The run ended with no cell visited and no request placed, though the area map was on.",
            "the render thread's camera read or the library thread does not work on this build",
            "check the view probe's area line (CMAC_VIEW_PROBE) in a standing run",
        );
    }
    if events.iter().any(|e| AreaLearned::of(e).overrun) {
        warn(
            "overrun",
            "requests came faster than the area map drains".into(),
            "Some requests were written over in the ring before the area thread read them; they are not in the map.",
            "the ring (65,536 requests a fold) is too small for this PC's streaming",
            "grow the ring (2^18) in dstorage::area",
        );
    }
    if a.unplaced {
        warn(
            "unplaced",
            "most requests came while the place was unsettled".into(),
            "Over 5% of the run's requests were asked during loads or right after a teleport and never found a settled cell.",
            "loads, cuts or the camera jumping (a replay, the map screen)",
            "compare with a drive without fast travel",
        );
    }
    out
}

/// The loading ahead's verdicts (detector 898 `library_learning` adds them).
pub fn prefetch(view: &View<'_>) -> Vec<Verdict> {
    let mut out = Vec::new();
    let state = view.events_of(EventKind::PrefetchState).last();
    if let Some(e) = state {
        let s = PrefetchState::of(e);
        if s.why != 0 {
            let why = PREFETCH_WHY.get(s.why as usize).copied().unwrap_or("not known");
            let mut v = Verdict::new(Severity::Info, format!("loading ahead off: {why}"));
            v.what = format!("The learning library ran without its loading ahead ({why}); budget {} MiB.", s.budget_mib);
            v.cause = "CMAC_LIBRARY_PREFETCH, the PC's RAM tier, or no camera on this build".into();
            v.confidence = 1.0;
            v.events.push(e.id);
            v.key = "learning:prefetch:off".into();
            out.push(v);
            return out;
        }
    }
    let minutes: Vec<_> = view.events_of(EventKind::PrefetchMinute).collect();
    let Some(last) = minutes.last() else { return out };
    let (mut hits, mut not_warm, mut read, mut waste) = (0, 0, 0, 0);
    for e in &minutes {
        let m = PrefetchMinute::of(e);
        hits += m.warm_hits;
        not_warm += m.store_not_warm;
        read += m.mib_read;
        waste += m.mib_waste;
    }
    let (mut raced, mut ticks, mut pauses) = (0, 0, [0u64; 5]);
    for e in view.events_of(EventKind::PrefetchMore) {
        let m = PrefetchMore::of(e);
        raced += m.raced;
        ticks += m.ticks;
        for (p, n) in pauses.iter_mut().zip(m.pauses) {
            *p += n;
        }
    }
    let permille = (hits * 1000).checked_div(hits + not_warm);
    let level = PrefetchMinute::of(last).level;
    // This run against the last runs' (906, newest first).
    let history: Vec<u64> = state.map(|e| PrefetchState::of(e).runs.into_iter().filter(|r| *r > 0).collect()).unwrap_or_default();
    let trend = match (permille, history.len()) {
        (None, _) => "no store answers to judge".to_string(),
        (Some(_), 0) => "learning, no history".to_string(),
        (Some(p), _) => {
            let mut last3: Vec<u64> = history.iter().take(3).copied().collect();
            last3.sort_unstable();
            let median = last3[last3.len() / 2];
            format!("{} (the last runs' median {median}‰)", if p > median { "rising" } else { "flat" })
        }
    };
    let mut v = Verdict::new(
        Severity::Info,
        format!("loading ahead: {}‰ of store answers came warm this run; {trend}", permille.unwrap_or(0)),
    );
    v.what = format!(
        "{hits} warm hits, {not_warm} store hits not warm; {read} MiB read ahead, {waste} MiB never used; turn-down level \
         {level}; the last runs' warm ‰ (newest first): {history:?}."
    );
    v.cause = "CMAC_LIBRARY_PREFETCH on: the next cells' records read into RAM ahead of the game's requests".into();
    v.confidence = 0.8;
    v.frames = (u64::from(minutes[0].frame), u64::from(last.frame));
    v.us = (minutes[0].us, last.us);
    v.events.push(last.id);
    v.key = "learning:prefetch".into();
    out.push(v);
    let mut add = |severity, key: &str, title: String, what: String, cause: &str| {
        let mut w = Verdict::new(severity, title);
        w.what = what;
        w.cause = cause.into();
        w.confidence = 0.7;
        w.events.push(last.id);
        w.frames = (u64::from(last.frame), u64::from(last.frame));
        w.key = format!("learning:prefetch:{key}");
        out.push(w);
    };
    if read >= WASTE_MIN_MIB && waste * 1000 > read * WASTE_PERMILLE {
        let top = pauses.iter().enumerate().max_by_key(|(_, n)| **n).map_or("none", |(i, _)| PREFETCH_PAUSES[i]);
        add(
            Severity::Warning,
            "wrong",
            format!("the loading ahead guessed wrong: {waste} of {read} MiB read ahead went unused"),
            format!("Turn-down level {level} at the end; the top pause was: {top}."),
            "the cells chosen (heading, learned moves) did not match where the game asked",
        );
    }
    let with_camera = ticks.saturating_sub(pauses[0]);
    let starved = pauses[1] + pauses[2];
    if with_camera > 0 && starved * 1000 > with_camera * STARVED_PERMILLE {
        let memory = pauses[1] > pauses[2];
        add(
            Severity::Warning,
            "starved",
            "the loading ahead almost never ran".into(),
            format!(
                "{starved} of {with_camera} ticks with a camera paused for {}.",
                if memory { "short memory (the PC was short of RAM)" } else { "a waiting game read" }
            ),
            if memory { "the PC's free RAM under 2 GiB" } else { "the game's reads keep every worker busy" },
        );
    }
    if hits > 0 && raced * 1000 > hits * LATE_PERMILLE {
        add(
            Severity::Info,
            "late",
            format!("the loading ahead was late: {raced} reads asked while being read ahead"),
            format!("{raced} raced against {hits} warm hits: the look-ahead (3 s) may be too short."),
            "the game asked as the record was being read",
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;
    use crate::schema::EventRec;

    fn rec(id: u64, kind: EventKind, (aux, p): (u16, [u64; 4])) -> EventRec {
        EventRec { id, us: id * 1000, frame: id as u32, kind: kind as u16, aux, p, ..Default::default() }
    }

    fn view(events: &[EventRec]) -> View<'_> {
        View { frames: &[], events, history: &[], source: Source::None, online: false }
    }

    fn area(id: u64, a: AreaLearned) -> EventRec {
        rec(id, EventKind::AreaLearned, a.event())
    }

    #[test]
    fn a_healthy_map_is_one_info_line_with_its_growth() {
        let v = area_map(&view(&[
            area(1, AreaLearned { cells: 10, keys: 100, camera: true, ..Default::default() }),
            area(2, AreaLearned { last: true, camera: true, cells: 40, keys: 900, visited: 12, placed: 5000, moves: 30, ..Default::default() }),
        ]));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("40 cells, 900 keys"), "{}", v[0].title);
        assert!(v[0].what.starts_with("From 10 cells and 100 keys"), "{}", v[0].what);
        assert!(area_map(&view(&[])).is_empty());
    }

    #[test]
    fn the_three_area_warnings_fire() {
        let v = area_map(&view(&[area(1, AreaLearned { last: true, camera: true, overrun: true, unplaced: true, ..Default::default() })]));
        let keys: Vec<&str> = v.iter().map(|v| v.key.as_str()).collect();
        assert_eq!(keys, ["learning:area", "learning:area:nowhere", "learning:area:overrun", "learning:area:unplaced"]);
        assert!(v[1..].iter().all(|w| w.severity == Severity::Warning));
    }

    fn minute(id: u64, hits: u64, not: u64, read: u64, waste: u64) -> EventRec {
        rec(id, EventKind::PrefetchMinute, PrefetchMinute { warm_hits: hits, store_not_warm: not, mib_read: read, mib_waste: waste, ..Default::default() }.event())
    }

    fn more(id: u64, raced: u64, pauses: [u64; 5], ticks: u64) -> EventRec {
        rec(id, EventKind::PrefetchMore, PrefetchMore { raced, pauses, ticks, ..Default::default() }.event())
    }

    fn state(id: u64, why: u64, runs: [u64; 4]) -> EventRec {
        rec(id, EventKind::PrefetchState, PrefetchState { why, runs, budget_mib: 2048, tier: 3, run: 4 }.event())
    }

    #[test]
    fn off_says_why() {
        let v = prefetch(&view(&[state(1, 3, [0; 4])]));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].title, "loading ahead off: small RAM");
    }

    #[test]
    fn a_first_run_is_learning_and_a_better_run_is_rising() {
        let v = prefetch(&view(&[state(1, 0, [0; 4]), minute(2, 30, 70, 100, 10), more(3, 0, [0; 5], 600)]));
        assert!(v[0].title.contains("300‰") && v[0].title.contains("learning, no history"), "{}", v[0].title);
        let v = prefetch(&view(&[state(1, 0, [400, 300, 200, 0]), minute(2, 50, 50, 100, 10), more(3, 0, [0; 5], 600)]));
        assert!(v[0].title.contains("rising (the last runs' median 300‰)"), "{}", v[0].title);
        let v = prefetch(&view(&[state(1, 0, [600, 550, 500, 0]), minute(2, 50, 50, 100, 10)]));
        assert!(v[0].title.contains("flat"), "{}", v[0].title);
        assert_eq!(v.len(), 1);
    }

    #[test]
    fn waste_starving_and_lateness_are_said() {
        let v = prefetch(&view(&[state(1, 0, [0; 4]), minute(2, 100, 10, 300, 200), more(3, 20, [100, 0, 900, 0, 0], 1100)]));
        let keys: Vec<&str> = v.iter().map(|v| v.key.as_str()).collect();
        assert_eq!(keys, ["learning:prefetch", "learning:prefetch:wrong", "learning:prefetch:starved", "learning:prefetch:late"]);
        assert_eq!(v[1].severity, Severity::Warning);
        assert!(v[2].what.contains("a waiting game read"), "{}", v[2].what);
        // Under the lines: quiet.
        let v = prefetch(&view(&[minute(2, 100, 10, 200, 150), more(3, 5, [0, 0, 100, 0, 0], 1000)]));
        assert_eq!(v.len(), 1);
    }
}
