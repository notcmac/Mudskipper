//! The learning plan's A1 (2026-12-23): the CMAC engine's learning library, from its events
//! 898 `library_minute` (each minute: lookups, live size, the run's hit ‰ and the last two
//! runs'), 901 `library_upkeep` (each upkeep action, with a note of the run's thrash) and 905
//! `learning_reset`. Detector 898 `library_learning`; A2's and A4's verdicts join it later.
//! Counts only: the events carry no key, path, position or file name.

use super::{Severity, Verdict, View};
use crate::payload::learning::{LearningReset, LibraryMinute, LibraryUpkeep, RESET_LIBRARY, RESET_TUNING, UPKEEP_WHAT};
use crate::schema::EventKind;

/// Entries dropped and stored again in one run, in ‰ of those stored, above which the cap is
/// too small for one drive's data.
pub const THRASH_PERMILLE: u64 = 10;
/// Fewer stored entries than this say nothing about thrash.
pub const THRASH_MIN_STORED: u64 = 100;

/// `name=N` in a 901 note (`thrash=N; stored=N; punched_mib=N; ...`).
fn note_value(note: &str, name: &str) -> Option<u64> {
    note.split(';').find_map(|part| part.trim().strip_prefix(name)?.strip_prefix('=')?.trim().parse().ok())
}

/// Whether a run dropped too many entries it then stored again. Pure.
fn thrashing(thrash: u64, stored: u64) -> bool {
    stored >= THRASH_MIN_STORED && thrash * 1000 > stored * THRASH_PERMILLE
}

/// The library's line (info) with its run-by-run hit rate; warnings when it is full of the
/// run's own data or drops entries it then stores again; a line per upkeep kind and per reset.
pub fn library_learning(view: &View<'_>) -> Vec<Verdict> {
    let mut out = Vec::new();
    let minutes: Vec<_> = view.events_of(EventKind::LibraryMinute).filter(|e| LibraryMinute::of(e).library).collect();
    if let Some(last) = minutes.last() {
        let m = LibraryMinute::of(last);
        let mut v = Verdict::new(
            Severity::Info,
            format!(
                "learning library: {} entries, {} MiB; hits {}‰ this run (last run {}‰, the one before {}‰), run {}",
                m.entries, m.mib, m.hit_permille, m.hit_permille_last, m.hit_permille_before, m.run
            ),
        );
        let per_minute: Vec<String> = minutes
            .iter()
            .map(|e| {
                let m = LibraryMinute::of(e);
                (m.hits * 1000).checked_div(m.hits + m.misses).map_or_else(|| "-".to_string(), |p| p.to_string())
            })
            .collect();
        v.what = format!(
            "The store's hit ‰ minute by minute: {}. A library that learns shows the run's ‰ climbing over the last runs'.{}",
            per_minute.join(" "),
            if m.identity_changed { " The store was emptied at this start (another decoder or format)." } else { "" }
        );
        v.cause = "CMAC_LIBRARY on: decoded results kept across runs, the coldest dropped past the cap".into();
        v.confidence = 0.9;
        v.frames = (u64::from(minutes[0].frame), u64::from(last.frame));
        v.us = (minutes[0].us, last.us);
        v.events.push(last.id);
        v.key = "learning:library".into();
        out.push(v);
        if let Some(full) = minutes.iter().find(|e| LibraryMinute::of(e).at_cap) {
            let mut w = Verdict::new(Severity::Warning, "the learning library is full of this run's data".to_string());
            w.what = "Past its cap the library found nothing to drop: everything in it was used in this run, so new \
                      results were not kept."
                .into();
            w.cause = "the library's size is too small for one drive's streaming".into();
            w.confidence = 0.8;
            w.events.push(full.id);
            w.frames = (u64::from(full.frame), u64::from(full.frame));
            w.next.push("raise the library size (Settings, or CMAC_DSTORAGE_CACHE_GB)".into());
            w.key = "learning:library:full".into();
            out.push(w);
        }
        // The drive's reserve, not the cap, stopped the store: a larger library would not help
        // (review of waves 0-2: this read as "full" and advised raising the size).
        if let Some(full) = minutes.iter().find(|e| LibraryMinute::of(e).drive_full) {
            let mut w = Verdict::new(Severity::Warning, "the learning library's drive is nearly full".to_string());
            w.what = "The store kept the drive's free-space reserve and stopped storing new results; the \
                      library is under its cap."
                .into();
            w.cause = "little free space on the drive that holds the cache (or a drive without sparse files, \
                       where dropped entries give no space back until a compaction)"
                .into();
            w.confidence = 0.8;
            w.events.push(full.id);
            w.frames = (u64::from(full.frame), u64::from(full.frame));
            w.next.push("free space on that drive, or move the cache to a roomier NTFS drive".into());
            w.key = "learning:library:drive_full".into();
            out.push(w);
        }
    }
    let upkeep: Vec<_> = view.events_of(EventKind::LibraryUpkeep).collect();
    if let Some(last) = upkeep.last() {
        let mut kinds = [0u64; UPKEEP_WHAT.len()];
        let (mut dropped, mut dropped_mib) = (0u64, 0u64);
        for e in &upkeep {
            let u = LibraryUpkeep::of(e);
            if let Some(k) = kinds.get_mut(usize::from(u.what)) {
                *k += 1;
            }
            // Evicted a batch, the player's cap lowered, the drive's reserve.
            if matches!(u.what, 1 | 7 | 8) {
                dropped += u.entries;
                dropped_mib += u.mib;
            }
        }
        let said: Vec<String> =
            kinds.iter().enumerate().filter(|(_, n)| **n > 0).map(|(k, n)| format!("{} ×{n}", UPKEEP_WHAT[k])).collect();
        let note = view.note(last.id).unwrap_or("");
        let mut v = Verdict::new(Severity::Info, format!("learning library upkeep: {}", said.join(", ")));
        v.what = format!(
            "{dropped} entries ({dropped_mib} MiB) dropped this run; {} MiB given back in place; {} reads met a dropped \
             entry's old place (decoded again, not damage).",
            note_value(note, "punched_mib").unwrap_or(0),
            note_value(note, "bad_after_evict").unwrap_or(0)
        );
        v.cause = "the library's cap, the drive's reserve, or its start-up checks".into();
        v.confidence = 0.9;
        v.events.push(last.id);
        v.key = "learning:library:upkeep".into();
        out.push(v);
        let (thrash, stored) = (note_value(note, "thrash").unwrap_or(0), note_value(note, "stored").unwrap_or(0));
        if thrashing(thrash, stored) {
            let mut w =
                Verdict::new(Severity::Warning, format!("the learning library dropped {thrash} entries it then stored again"));
            w.what = format!(
                "{thrash} of the {stored} entries stored this run had been dropped earlier in the same run: the cap is \
                 smaller than one drive's data, so the library works against itself."
            );
            w.cause = "the library's size is too small".into();
            w.confidence = 0.7;
            w.events.push(last.id);
            w.next.push("raise the library size (Settings, or CMAC_DSTORAGE_CACHE_GB)".into());
            w.key = "learning:library:thrash".into();
            out.push(w);
        }
    }
    for e in view.events_of(EventKind::LearningReset) {
        let r = LearningReset::of(e);
        let what: Vec<&str> = [(RESET_LIBRARY, "the library"), (RESET_TUNING, "the tuning")]
            .iter()
            .filter(|(b, _)| r.what & b != 0)
            .map(|(_, n)| *n)
            .collect();
        // Its age says when: the engine reads the marker at the first start with the library on,
        // which can be some runs after the reset (review of waves 0-2).
        let when = match r.age_days {
            0 => "less than a day".to_string(),
            1 => "1 day".to_string(),
            n => format!("{n} days"),
        };
        let mut v =
            Verdict::new(Severity::Info, format!("learning reset {when} before this run: {}", what.join(" and ")));
        v.what = format!(
            "{} MiB removed by the player; the library learns again from nothing since then (read at the first start \
             with the library on after the reset).",
            r.mib
        );
        v.cause = "the launcher's reset".into();
        v.confidence = 1.0;
        v.events.push(e.id);
        v.key = "learning:library:reset".into();
        out.push(v);
    }
    // A4's verdicts (events 900, 902, 906; wave 3).
    out.extend(super::area_map::prefetch(view));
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

    fn run(events: &[EventRec]) -> Vec<Verdict> {
        library_learning(&View { frames: &[], events, history: &[], source: Source::None, online: false })
    }

    fn minute(id: u64, hits: u64, misses: u64, at_cap: bool) -> EventRec {
        let m = LibraryMinute {
            library: true,
            at_cap,
            hits,
            misses,
            entries: 70_000,
            mib: 30_000,
            hit_permille: 600,
            hit_permille_last: 500,
            run: 9,
            ..Default::default()
        };
        rec(id, EventKind::LibraryMinute, m.event())
    }

    #[test]
    fn no_library_no_line() {
        assert!(run(&[]).is_empty());
        let off = LibraryMinute { hits: 5, ..Default::default() };
        assert!(run(&[rec(1, EventKind::LibraryMinute, off.event())]).is_empty(), "Phase 0's 898 without the library");
    }

    #[test]
    fn the_line_gives_the_hit_rate_run_by_run_and_a_full_library_warns() {
        let v = run(&[minute(1, 60, 40, false), minute(2, 0, 0, false), minute(3, 90, 10, true)]);
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("600‰ this run (last run 500‰"), "{}", v[0].title);
        assert!(v[0].what.contains("600 - 900"), "{}", v[0].what);
        assert!(v.len() == 2 && v[1].severity == Severity::Warning && v[1].key.ends_with(":full"), "{v:?}");
    }

    #[test]
    fn upkeep_is_counted_and_thrash_over_one_percent_warns() {
        assert_eq!(note_value("thrash=3; stored=200; punched_mib=7", "stored"), Some(200));
        assert_eq!(note_value("thrash=3", "punched_mib"), None);
        assert!(!thrashing(1, 100) && thrashing(2, 100), "over 1%");
        assert!(!thrashing(50, 99), "too few stored to say");
        let u = LibraryUpkeep { what: 1, entries: 40, mib: 9, ..Default::default() };
        // Notes live in the session; without one, only the info line.
        let v = run(&[rec(5, EventKind::LibraryUpkeep, u.event())]);
        assert_eq!(v.len(), 1);
        assert!(v[0].title.contains("evicted a batch ×1"), "{}", v[0].title);
        assert!(v[0].what.starts_with("40 entries (9 MiB) dropped"), "{}", v[0].what);
    }

    #[test]
    fn a_reset_is_said() {
        let r = LearningReset { what: RESET_LIBRARY | RESET_TUNING, mib: 2048, by: 1, ..Default::default() };
        let v = run(&[rec(1, EventKind::LearningReset, r.event())]);
        assert_eq!(v.len(), 1);
        assert!(v[0].title.contains("the library and the tuning"), "{}", v[0].title);
        assert!(v[0].title.contains("less than a day before this run"), "{}", v[0].title);
        let old = LearningReset { what: RESET_LIBRARY, age_days: 12, by: 1, ..Default::default() };
        let v = run(&[rec(1, EventKind::LearningReset, old.event())]);
        assert!(v[0].title.starts_with("learning reset 12 days before this run"), "{}", v[0].title);
    }

    /// A full drive is not a full library: its own warning, and no advice to raise the size.
    #[test]
    fn a_full_drive_is_not_blamed_on_the_cap() {
        let mut drive = LibraryMinute { library: true, drive_full: true, hits: 5, ..Default::default() };
        let v = run(&[rec(1, EventKind::LibraryMinute, drive.event())]);
        assert_eq!(v.len(), 2, "{v:?}");
        assert!(v[1].key.ends_with(":drive_full") && v[1].severity == Severity::Warning);
        assert!(v.iter().all(|v| !v.key.ends_with(":full") && v.next.iter().all(|n| !n.contains("raise"))));
        drive.drive_full = false;
        assert_eq!(run(&[rec(1, EventKind::LibraryMinute, drive.event())]).len(), 1, "neither: the line only");
    }
}
