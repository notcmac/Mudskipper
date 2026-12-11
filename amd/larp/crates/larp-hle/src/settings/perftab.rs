// Ported from nvidia\larp (2026-12-11) to larp's AMD build: the F1 menu's Performance group.
//! The new look's Performance tab: what larp measures of the running
//! game, read from `larp_gpu::overlay::perfpage` for each drawing of the
//! tab. Its rows only show figures; nothing on it is chosen or changed.
//!
//! The figures are read only while the tab is the one shown. While it is,
//! the menu is drawn again once a second so that they stay current: each
//! drawing paints the menu's picture again at the next present, a cost of
//! the open menu only. With the menu closed or on another tab the tab
//! reads and costs nothing.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use larp_gpu::overlay::perfpage::{self, Section, Stat};

/// The tab's key in the catalogs.
pub(super) const NAME: &str = "look.tab.performance";

/// How often the tab is drawn again while it shows.
const EVERY: Duration = Duration::from_secs(1);

/// The tab's sections: their figures if the tab is the one shown, else only
/// their titles (the tab is not drawn, so nothing is measured for it).
pub(super) fn read(shown: bool) -> Vec<Section> {
    if shown {
        perfpage::sections()
    } else {
        titles()
    }
}

fn titles() -> Vec<Section> {
    perfpage::SECTIONS.iter().map(|&(title, about)| Section { title, about, stats: Vec::new() }).collect()
}

/// How many rows each section has: at least one, so that a section with no
/// figures yet is still shown and can be picked.
pub(super) fn counts(sections: &[Section]) -> Vec<usize> {
    sections.iter().map(|s| s.stats.len().max(1)).collect()
}

/// The row `row` of the section `section`: its label, its value and
/// whether it is worth a look (the row's pink dot). A row past the
/// figures there are is empty.
pub(super) fn row(sections: &[Section], section: usize, row: usize) -> (String, String, bool) {
    match sections.get(section).and_then(|s| s.stats.get(row)) {
        Some(Stat { label, value, warn }) => (label.clone(), value.clone(), *warn),
        None => (String::new(), "-".to_owned(), false),
    }
}

/// The help for a row of the section `section`: its title and what it shows.
pub(super) fn help(sections: &[Section], section: usize) -> (&'static str, &'static str) {
    match sections.get(section) {
        Some(s) => (s.title, s.about),
        None => (NAME, "look.perf.refresh"),
    }
}

/// The time of the last drawing for the tab.
static LAST: Mutex<Option<Instant>> = Mutex::new(None);

/// Whether the tab is due to be drawn again (once a second); true marks it drawn.
pub(super) fn due() -> bool {
    due_at(&mut LAST.lock().unwrap_or_else(|e| e.into_inner()), Instant::now())
}

fn due_at(last: &mut Option<Instant>, now: Instant) -> bool {
    match *last {
        Some(at) if now.saturating_duration_since(at) < EVERY => false,
        _ => {
            *last = Some(now);
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Vec<Section> {
        let mut s = titles();
        s[0].stats = vec![
            Stat { label: "Frame rate".into(), value: "60 fps".into(), warn: false },
            Stat { label: "1% low".into(), value: "20 fps".into(), warn: true },
        ];
        s
    }

    #[test]
    fn every_section_has_a_row() {
        let s = sample();
        let counts = counts(&s);
        assert_eq!(counts.len(), perfpage::SECTIONS.len());
        assert_eq!(counts[0], 2);
        assert!(counts.iter().all(|&n| n >= 1));
    }

    #[test]
    fn rows_and_help_are_read_safely() {
        let s = sample();
        assert_eq!(row(&s, 0, 1), ("1% low".to_owned(), "20 fps".to_owned(), true));
        assert_eq!(row(&s, 1, 0), (String::new(), "-".to_owned(), false));
        assert_eq!(row(&s, 99, 0).1, "-");
        assert_eq!(help(&s, 0), perfpage::SECTIONS[0]);
        assert_eq!(help(&s, 99).0, NAME);
    }

    #[test]
    fn drawn_again_once_a_second() {
        let start = Instant::now();
        let mut last = None;
        assert!(due_at(&mut last, start));
        assert!(!due_at(&mut last, start + Duration::from_millis(500)));
        assert!(due_at(&mut last, start + Duration::from_millis(1000)));
        assert!(!due_at(&mut last, start + Duration::from_millis(1999)));
    }
}
