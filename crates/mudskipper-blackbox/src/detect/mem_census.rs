//! `window_duplicates` (plan Phase G item 2, census part, 2026-12-19): how
//! much of the windows of title memory lying over the texture pool's page
//! windows is a true duplicate of a texture copy already on the card, from
//! the census's events (`MUD_WINDOW_CENSUS=1`, code [`EVENT_CENSUS`] every
//! 10 s: aux the windows; p = [their bytes, the bytes card texture copies
//! with a known upload hold too, the bytes of windows 95 % or more so
//! duplicated, of those the bytes of windows only views and copies read];
//! the note is the census's line), and the report's section
//! ([`section_md`], [`section_html`]).
//!
//! In the drive of 2026-12-19 3.14 GB of windows lay over the pool's page
//! windows at the collapse. The verdict says how many GB of them serving
//! their reads from the texture copies would give back (plan item 2's
//! serving step, not built yet).

use super::{Severity, Step, Verdict, View};
use crate::read::Session;
use crate::schema::EventRec;
use std::fmt::Write;

/// The census's event code (the memory lane's reserved codes).
pub const EVENT_CENSUS: u16 = 155;
/// Duplicated bytes at the peak from which it is a warning.
pub const WORTH: u64 = 512 << 20;

fn gb(b: u64) -> f64 {
    b as f64 / f64::from(1 << 30)
}

fn mb(b: u64) -> u64 {
    b >> 20
}

/// The windows a census counted (aux, the note's bit left out).
fn windows(e: &EventRec) -> u64 {
    u64::from(e.aux & 0x7fff)
}

/// The census events of `events`: the one with the most windows' bytes
/// (the peak) and the last. Pure.
fn peak_and_last<'a>(events: impl Iterator<Item = &'a EventRec>) -> Option<(&'a EventRec, &'a EventRec, usize)> {
    let all: Vec<&EventRec> = events.filter(|e| e.kind == EVENT_CENSUS).collect();
    let peak = all.iter().copied().max_by_key(|e| (e.p[1], e.p[0]))?;
    let last = *all.last()?;
    Some((peak, last, all.len()))
}

/// The detector.
pub fn window_duplicates(view: &View<'_>) -> Vec<Verdict> {
    let Some((peak, last, looks)) = peak_and_last(view.events.iter()) else { return Vec::new() };
    let [all, dup, whole, served] = peak.p;
    let warn = dup >= WORTH;
    let mut v = Verdict::new(
        if warn { Severity::Warning } else { Severity::Info },
        format!(
            "windows over the texture pool: {:.2} GB of {:.2} GB are true duplicates of card texture copies (most at once)",
            gb(dup),
            gb(all)
        ),
    );
    v.what = format!(
        "{looks} censuses. At the most duplicated ({} windows): {} MB of windows lay over the pool's page windows, {} MB of their \
         bytes a texture copy on the card holds too (its upload known); windows wholly duplicated (95 %+) {} MB, of them read \
         only by views and copies {} MB. The last census: {} windows, {} MB, {} MB duplicated, {} MB wholly.",
        windows(peak),
        mb(all),
        mb(dup),
        mb(whole),
        mb(served),
        windows(last),
        mb(last.p[0]),
        mb(last.p[1]),
        mb(last.p[2]),
    );
    v.cause = if warn {
        "the title reads its texture pool's memory as plain memory too (buffer views, copies, draw inputs): each such read makes a \
         window copying bytes a texture copy on the card already holds"
            .into()
    } else {
        "the windows over the pool hold mostly bytes no texture copy on the card holds: serving from the texture copies saves little"
            .into()
    };
    v.confidence = 0.8;
    v.frames = (u64::from(peak.frame), u64::from(last.frame));
    v.us = (peak.us, last.us);
    v.events = vec![peak.id, last.id];
    v.steps.push(Step { us: peak.us, frame: u64::from(peak.frame), text: format!("{} MB duplicated of {} MB", mb(dup), mb(all)) });
    if warn {
        v.next.push(format!(
            "plan item 2's serving step: the wholly duplicated windows' reads served from the texture copies would give back up to \
             {:.2} GB ({:.2} GB with views and copies alone)",
            gb(whole),
            gb(served)
        ));
    }
    v.key = "memory:window_duplicates".into();
    vec![v]
}

/// The rows of the report's section: (what, the peak's, the last's). Pure.
fn rows(peak: &EventRec, last: &EventRec) -> Vec<(&'static str, String, String)> {
    let cell = |e: &EventRec, i: usize| format!("{} MB", mb(e.p[i]));
    vec![
        ("windows", windows(peak).to_string(), windows(last).to_string()),
        ("their bytes", cell(peak, 0), cell(last, 0)),
        ("bytes a card texture copy holds too", cell(peak, 1), cell(last, 1)),
        ("windows wholly duplicated (95 %+)", cell(peak, 2), cell(last, 2)),
        ("of them read only by views and copies", cell(peak, 3), cell(last, 3)),
    ]
}

/// The report's markdown section; empty without a census.
pub fn section_md(s: &Session) -> String {
    let mut o = String::new();
    let Some((peak, last, looks)) = peak_and_last(s.events().iter()) else { return o };
    let _ = writeln!(o, "## Windows over the texture pool (MUD_WINDOW_CENSUS, {looks} censuses)\n");
    let _ = writeln!(o, "| | most duplicated (frame {}) | last (frame {}) |", peak.frame, last.frame);
    let _ = writeln!(o, "|---|---|---|");
    for (what, p, l) in rows(peak, last) {
        let _ = writeln!(o, "| {what} | {p} | {l} |");
    }
    if let Some(note) = s.note(peak.id) {
        let _ = writeln!(o, "\n<details><summary>the census at the most duplicated</summary>\n\n{}\n\n</details>", note.replace('|', "/"));
    }
    o.push('\n');
    o
}

/// The report's HTML section; empty without a census.
pub fn section_html(s: &Session) -> String {
    use crate::report::html::esc;
    let mut o = String::new();
    let Some((peak, last, looks)) = peak_and_last(s.events().iter()) else { return o };
    let _ = write!(o, "<section id=\"window-census\"><h2>Windows over the texture pool (MUD_WINDOW_CENSUS, {looks} censuses)</h2>");
    let _ = write!(o, "<table><tr><th></th><th>most duplicated (frame {})</th><th>last (frame {})</th></tr>", peak.frame, last.frame);
    for (what, p, l) in rows(peak, last) {
        let _ = write!(o, "<tr><td>{}</td><td>{}</td><td>{}</td></tr>", esc(what), esc(&p), esc(&l));
    }
    o.push_str("</table>");
    if let Some(note) = s.note(peak.id) {
        let _ = write!(o, "<details><summary>the census at the most duplicated</summary><p class=\"mono\">{}</p></details>", esc(note));
    }
    o.push_str("</section>");
    o
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;

    const MB: u64 = 1 << 20;

    fn census(id: u64, frame: u32, windows: u16, p: [u64; 4]) -> EventRec {
        EventRec { id, us: u64::from(frame) * 100_000, frame, kind: EVENT_CENSUS, aux: windows | 0x8000, text: 0, thread: 1, p }
    }

    fn view(e: &[EventRec]) -> View<'_> {
        View { frames: &[], events: e, history: &[], source: Source::None, online: false }
    }

    #[test]
    fn nothing_without_a_census() {
        assert!(window_duplicates(&view(&[])).is_empty());
    }

    #[test]
    fn many_duplicated_gb_warn_and_name_the_serving_step() {
        let e = [
            census(1, 10, 300, [1500 * MB, 200 * MB, 100 * MB, 50 * MB]),
            census(2, 20, 667, [3300 * MB, 2048 * MB, 1800 * MB, 900 * MB]),
            census(3, 30, 431, [1900 * MB, 1000 * MB, 800 * MB, 400 * MB]),
        ];
        let v = window_duplicates(&view(&e));
        assert_eq!((v.len(), v[0].severity), (1, Severity::Warning));
        assert!(v[0].title.contains("2.00 GB of 3.22 GB"), "{}", v[0].title);
        assert!(v[0].what.contains("3 censuses. At the most duplicated (667 windows)"), "{}", v[0].what);
        assert!(v[0].what.contains("The last census: 431 windows"), "{}", v[0].what);
        assert_eq!(v[0].events, vec![2, 3]);
        assert!(v[0].next[0].contains("1.76 GB"), "{}", v[0].next[0]);
    }

    #[test]
    fn few_duplicated_bytes_are_info() {
        let e = [census(1, 10, 20, [400 * MB, 100 * MB, 0, 0])];
        let v = window_duplicates(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].next.is_empty());
    }

    #[test]
    fn the_section_rows_take_the_peak_and_the_last() {
        let (a, b) = (census(1, 10, 5, [10 * MB, 4 * MB, 2 * MB, MB]), census(2, 20, 7, [20 * MB, 0, 0, 0]));
        let both = [a, b];
        let (peak, last, n) = peak_and_last(both.iter()).unwrap();
        assert_eq!((peak.id, last.id, n), (1, 2, 2));
        let r = rows(peak, last);
        assert_eq!(r[0], ("windows", "5".into(), "7".into()));
        assert_eq!(r[2].1, "4 MB");
    }
}
