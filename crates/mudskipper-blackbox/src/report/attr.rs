//! The armed frame's draw table (black box phase 3, 2026-12-18): what every
//! draw, dispatch and mesh dispatch of one frame bound, so a broken surface
//! can be followed to the texture it read. The engine (the GPU crate's
//! `bbattr`) arms a frame on F4 / Ctrl+F4 (or an automatic trigger), records
//! one row a draw with every resource it binds, and writes the table as
//! [`EventKind::DrawTable`] events (CSV lines in their notes, cut into parts
//! of at most [`PART_BYTES`]) and as a CSV file. This module owns the CSV
//! format ([`HEADER`]), the cutting into parts ([`parts`]), reading the
//! tables back out of a session ([`tables`]) and their report section
//! ([`html`], [`md`]).
//!
//! One CSV line per (draw, resource use): a draw with nothing bound still
//! has one line (`use` = `draw`). Fields never hold commas ([`field`]).
//! The `pixel` column is kept empty for the later pixel history (the one
//! texel of the bound target copied after each draw).

use crate::read::Session;
use crate::schema::EventKind;
use std::collections::BTreeMap;
use std::fmt::Write;

/// The CSV columns, in order.
pub const COLUMNS: &[&str] = &[
    "frame",
    "draw",
    "kind",
    "program",
    "pipeline",
    "shaders",
    "groups",
    "use",
    "stage",
    "class",
    "root",
    "dword",
    "slot",
    "view",
    "address",
    "format",
    "dim",
    "width",
    "height",
    "mip_first",
    "mip_count",
    "shows",
    "uploaded",
    "written",
    "last_event",
    "last_event_kind",
    "pixel",
];

/// The CSV header line (no newline).
pub const HEADER: &str = "frame,draw,kind,program,pipeline,shaders,groups,use,stage,class,root,dword,slot,view,address,format,dim,width,height,mip_first,mip_count,shows,uploaded,written,last_event,last_event_kind,pixel";

/// Most bytes of CSV in one event's note (the black box keeps 4 KB a note).
pub const PART_BYTES: usize = 4000;
/// Most parts a table puts into the black box (about 1 MB); the CSV file has
/// the rest.
pub const MOST_PARTS: usize = 256;

/// What a slot shows that is worth a look (the `shows` column).
pub const SUSPECT_SHOWS: &[&str] = &["stand_in", "null", "kept_other", "no_view"];

/// A value for a CSV field: commas, quotes and line breaks become spaces or `;`.
pub fn field(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            ',' => ';',
            '"' | '\n' | '\r' => ' ',
            c => c,
        })
        .collect()
}

/// A CSV line's fields by column name.
pub fn get<'a>(line: &'a [String], column: &str) -> &'a str {
    COLUMNS.iter().position(|c| *c == column).and_then(|i| line.get(i)).map_or("", String::as_str)
}

/// Whether a line is worth a look: its slot shows a stand-in, null, another
/// texture or no view, or a texture event (late find, re-upload …) touched
/// its address shortly before.
pub fn suspect(line: &[String]) -> bool {
    SUSPECT_SHOWS.contains(&get(line, "shows")) || !get(line, "last_event").is_empty()
}

/// Cuts CSV `lines` (no header, no newlines) into note texts of at most
/// [`PART_BYTES`] bytes, the header first in part 0, at most [`MOST_PARTS`]
/// parts. When everything does not fit, the suspect lines go first (then the
/// rest in order) and the second value is true (cut). Pure.
pub fn parts(lines: &[String]) -> (Vec<String>, bool) {
    let total: usize = lines.iter().map(|l| l.len() + 1).sum::<usize>() + HEADER.len() + 1;
    let fits = total <= PART_BYTES * MOST_PARTS * 9 / 10;
    let order: Vec<&String> = if fits {
        lines.iter().collect()
    } else {
        let split = |want: bool| lines.iter().filter(move |l| suspect(&split_line(l)) == want);
        split(true).chain(split(false)).collect()
    };
    let mut out = vec![format!("{HEADER}\n")];
    let mut cut = false;
    for line in order {
        let line = if line.len() + 1 > PART_BYTES { &line[..floor_char(line, PART_BYTES - 1)] } else { line.as_str() };
        if out.last().is_some_and(|p| p.len() + line.len() + 1 > PART_BYTES) {
            if out.len() >= MOST_PARTS {
                cut = true;
                break;
            }
            out.push(String::new());
        }
        if let Some(p) = out.last_mut() {
            p.push_str(line);
            p.push('\n');
        }
    }
    (out, cut || !fits)
}

fn floor_char(s: &str, mut at: usize) -> usize {
    while at > 0 && !s.is_char_boundary(at) {
        at -= 1;
    }
    at
}

/// A CSV line's fields.
pub fn split_line(line: &str) -> Vec<String> {
    line.split(',').map(str::to_owned).collect()
}

/// One armed frame's table as the black box holds it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Table {
    pub frame: u64,
    /// Rows (draws and dispatches) of the whole table.
    pub draws: u64,
    /// The table was cut to fit (the CSV file has it all).
    pub cut: bool,
    /// Parts found / parts expected (the last part's number + 1).
    pub parts: usize,
    /// The CSV file's path, if the event named it.
    pub file: String,
    /// The lines (without the header), as fields.
    pub lines: Vec<Vec<String>>,
}

impl Table {
    /// Distinct draws with at least one suspect line.
    pub fn suspect_draws(&self) -> usize {
        let mut d: Vec<&str> = self.lines.iter().filter(|l| suspect(l)).map(|l| get(l, "draw")).collect();
        d.sort_unstable();
        d.dedup();
        d.len()
    }

    /// Lines by `shows` value.
    pub fn shows_counts(&self) -> BTreeMap<String, u64> {
        let mut m = BTreeMap::new();
        for l in &self.lines {
            let s = get(l, "shows");
            if !s.is_empty() {
                *m.entry(s.to_owned()).or_insert(0) += 1;
            }
        }
        m
    }
}

/// The draw tables of a session, by armed frame.
pub fn tables(s: &Session) -> Vec<Table> {
    let mut by: BTreeMap<u64, (Table, BTreeMap<u64, String>)> = BTreeMap::new();
    for e in s.events_of(EventKind::DrawTable) {
        let (frame, part, draws) = (e.p[0], e.p[1], e.p[3]);
        let entry = by.entry(frame).or_insert_with(|| (Table { frame, ..Table::default() }, BTreeMap::new()));
        entry.0.draws = entry.0.draws.max(draws);
        entry.0.cut |= e.aux & 1 != 0;
        if entry.0.file.is_empty() {
            entry.0.file = s.string(crate::StrId(e.text)).unwrap_or("").to_owned();
        }
        if let Some(note) = s.note(e.id) {
            entry.1.insert(part, note.to_owned());
        }
    }
    by.into_values()
        .map(|(mut t, notes)| {
            t.parts = notes.len();
            for text in notes.values() {
                for line in text.lines().filter(|l| !l.is_empty() && *l != HEADER) {
                    t.lines.push(split_line(line));
                }
            }
            t
        })
        .collect()
}

/// Most lines the report shows per table.
pub const SHOWN_LINES: usize = 60;

/// The lines of `t` the report shows: the suspect ones only (2026-12-18).
fn shown(t: &Table) -> Vec<&Vec<String>> {
    let mut v: Vec<&Vec<String>> = t.lines.iter().filter(|l| suspect(l)).collect();
    v.truncate(SHOWN_LINES);
    v
}

// ---- the CSV file beside the session (2026-12-18) ----
//
// session-1797564062's six tables were 42 to 99 MB of plain CSV each. The
// file is gzip now (`<session>.draws-<frame>.csv.gz`), by default with the
// lines to look at only (all of them with `MUD_BB_ATTR_FULL=1`), within
// [`FILE_MOST_BYTES`]; a summary per program goes beside it
// (`<session>.draws-<frame>.programs.csv`).

/// The most bytes a table's gzip file takes by default.
pub const FILE_MOST_BYTES: usize = 5 << 20;

/// `bytes` as a gzip stream (level 6).
pub fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut buf = vec![0u8; zlib_rs::compress_bound(bytes.len()) + 64];
    let cfg = zlib_rs::DeflateConfig { window_bits: 31, ..zlib_rs::DeflateConfig::new(6) };
    let (packed, rc) = zlib_rs::compress_slice(&mut buf, bytes, cfg);
    debug_assert_eq!(rc, zlib_rs::ReturnCode::Ok);
    let n = packed.len();
    buf.truncate(n);
    buf
}

/// A table's file: the header and `lines` (all with `full`, else the
/// suspect ones), gzip, cut to [`FILE_MOST_BYTES`] unless `full` (the
/// lines kept halved until it fits). Gives the bytes, the lines kept and
/// whether it was cut. Pure.
pub fn file(lines: &[String], full: bool) -> (Vec<u8>, usize, bool) {
    let chosen: Vec<&String> = if full { lines.iter().collect() } else { lines.iter().filter(|l| suspect(&split_line(l))).collect() };
    let mut keep = chosen.len();
    loop {
        let mut text = String::with_capacity(chosen[..keep].iter().map(|l| l.len() + 1).sum::<usize>() + HEADER.len() + 1);
        text.push_str(HEADER);
        text.push('\n');
        for l in &chosen[..keep] {
            text.push_str(l);
            text.push('\n');
        }
        let gz = gzip(text.as_bytes());
        if full || gz.len() <= FILE_MOST_BYTES || keep == 0 {
            return (gz, keep, keep < chosen.len());
        }
        keep /= 2;
    }
}

/// Per program: draws, lines, lines to look at and their `shows`, most
/// suspect first, as CSV (`program,draws,lines,suspect,stand_in,null,
/// kept_other,no_view,last_event`). Pure.
pub fn programs(lines: &[String]) -> String {
    #[derive(Default)]
    struct P {
        draws: std::collections::BTreeSet<String>,
        lines: u64,
        suspect: u64,
        shows: [u64; 4],
        events: u64,
    }
    let mut by: BTreeMap<String, P> = BTreeMap::new();
    for l in lines {
        let f = split_line(l);
        let p = by.entry(get(&f, "program").to_owned()).or_default();
        p.draws.insert(get(&f, "draw").to_owned());
        p.lines += 1;
        if suspect(&f) {
            p.suspect += 1;
        }
        if let Some(i) = SUSPECT_SHOWS.iter().position(|s| *s == get(&f, "shows")) {
            p.shows[i] += 1;
        }
        p.events += u64::from(!get(&f, "last_event").is_empty());
    }
    let mut rows: Vec<(String, P)> = by.into_iter().collect();
    rows.sort_by_key(|(_, p)| std::cmp::Reverse(p.suspect));
    let mut o = String::from("program,draws,lines,suspect,stand_in,null,kept_other,no_view,last_event\n");
    for (name, p) in rows {
        let _ = writeln!(
            o,
            "{},{},{},{},{},{},{},{},{}",
            field(&name),
            p.draws.len(),
            p.lines,
            p.suspect,
            p.shows[0],
            p.shows[1],
            p.shows[2],
            p.shows[3],
            p.events
        );
    }
    o
}

const SHOWN_COLUMNS: &[&str] =
    &["draw", "kind", "program", "use", "slot", "view", "address", "format", "width", "height", "mip_first", "mip_count", "shows", "uploaded", "last_event", "last_event_kind"];

/// The report's section on the armed frames' draw tables (empty when the
/// session has none).
pub fn html(tables: &[Table]) -> String {
    if tables.is_empty() {
        return String::new();
    }
    let esc = super::html::esc;
    let mut o = String::new();
    let _ = write!(o, "<section id=\"draw-tables\"><h2>Armed frames: what each draw bound</h2>");
    for t in tables {
        let counts: Vec<String> = t.shows_counts().iter().map(|(k, v)| format!("{k} {v}")).collect();
        let _ = write!(
            o,
            "<h3>Frame {}</h3><p>{} draws, {} lines, {} draws with something to look at; slots: {}{}{}</p>",
            t.frame,
            t.draws,
            t.lines.len(),
            t.suspect_draws(),
            esc(&counts.join(", ")),
            if t.cut { " (cut to fit; the CSV file has it all)" } else { "" },
            if t.file.is_empty() { String::new() } else { format!(" <code>{}</code>", esc(&t.file)) }
        );
        o.push_str("<table><tr>");
        for c in SHOWN_COLUMNS {
            let _ = write!(o, "<th>{}</th>", esc(c));
        }
        o.push_str("</tr>");
        for l in shown(t) {
            o.push_str(if suspect(l) { "<tr class=\"bad\">" } else { "<tr>" });
            for c in SHOWN_COLUMNS {
                let _ = write!(o, "<td>{}</td>", esc(get(l, c)));
            }
            o.push_str("</tr>");
        }
        o.push_str("</table>");
    }
    o.push_str("</section>");
    o
}

/// The markdown form of [`html`].
pub fn md(tables: &[Table]) -> String {
    let mut o = String::new();
    if tables.is_empty() {
        return o;
    }
    o.push_str("## Armed frames: what each draw bound\n\n");
    for t in tables {
        let counts: Vec<String> = t.shows_counts().iter().map(|(k, v)| format!("{k} {v}")).collect();
        let _ = writeln!(
            o,
            "- frame {}: {} draws, {} lines, {} draws with something to look at; slots: {}{}",
            t.frame,
            t.draws,
            t.lines.len(),
            t.suspect_draws(),
            counts.join(", "),
            if t.cut { " (cut)" } else { "" }
        );
        for l in shown(t).into_iter().filter(|l| suspect(l)).take(20) {
            let _ = writeln!(
                o,
                "  - draw {} {} {}: {} slot {} {} {} fmt {} {}x{} shows {} uploaded {} last event {} {}",
                get(l, "draw"),
                get(l, "kind"),
                get(l, "program"),
                get(l, "use"),
                get(l, "slot"),
                get(l, "view"),
                get(l, "address"),
                get(l, "format"),
                get(l, "width"),
                get(l, "height"),
                get(l, "shows"),
                get(l, "uploaded"),
                get(l, "last_event"),
                get(l, "last_event_kind")
            );
        }
    }
    o.push('\n');
    o
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Config, Pump, Recorder, StrId};
    use std::sync::Arc;

    fn line(draw: u32, shows: &str, last: &str) -> String {
        let mut f = vec![String::new(); COLUMNS.len()];
        f[0] = "7".into();
        f[1] = draw.to_string();
        f[2] = "draw".into();
        f[7] = "view".into();
        f[21] = shows.into();
        f[24] = last.into();
        f.join(",")
    }

    #[test]
    fn the_file_holds_the_lines_to_look_at_gzipped_and_a_summary_by_program() {
        let lines: Vec<String> = (0..1000).map(|i| line(i, if i % 10 == 0 { "null" } else { "own" }, "")).collect();
        let (gz, kept, cut) = file(&lines, false);
        assert_eq!((gz[0], gz[1]), (0x1f, 0x8b), "a gzip stream");
        assert_eq!((kept, cut), (100, false));
        let (_, all, _) = file(&lines, true);
        assert_eq!(all, 1000);
        let p = programs(&lines);
        assert!(p.starts_with("program,draws,lines,suspect,"));
        assert!(p.lines().nth(1).unwrap().ends_with(",1000,1000,100,0,100,0,0,0"), "{p}");
    }

    #[test]
    fn header_matches_columns() {
        assert_eq!(HEADER, COLUMNS.join(","));
        assert_eq!(field("a,b\"c\nd"), "a;b c d");
    }

    #[test]
    fn small_tables_keep_their_order_in_one_part() {
        let lines: Vec<String> = (0..10).map(|i| line(i, "own", "")).collect();
        let (p, cut) = parts(&lines);
        assert!(!cut);
        assert_eq!(p.len(), 1);
        assert!(p[0].starts_with(HEADER));
        assert_eq!(p[0].lines().count(), 11);
    }

    #[test]
    fn big_tables_put_suspect_lines_first_and_say_they_were_cut() {
        let mut lines: Vec<String> = (0..40_000).map(|i| line(i, "own", "")).collect();
        lines.push(line(99_999, "stand_in", ""));
        let (p, cut) = parts(&lines);
        assert!(cut);
        assert!(p.len() <= MOST_PARTS);
        assert!(p.iter().all(|x| x.len() <= PART_BYTES));
        assert!(p[0].lines().nth(1).unwrap().contains("stand_in"));
    }

    #[test]
    fn tables_are_read_back_from_a_session() {
        let dir = tempfile::tempdir().unwrap();
        let rec = Arc::new(Recorder::new(4 << 20));
        let mut c = Config::new("test");
        c.dir = dir.path().to_owned();
        c.ring_bytes = 4 << 20;
        let mut pump = Pump::create(rec.clone(), c).unwrap();
        let lines = vec![line(0, "own", ""), line(1, "kept_other", "120"), line(1, "own", "")];
        let (p, cut) = parts(&lines);
        let file = rec.intern("x.draws-7.csv");
        for (i, text) in p.iter().enumerate() {
            rec.event_raw(EventKind::DrawTable as u16, u16::from(cut), file, [7, i as u64, text.lines().count() as u64, 2], Some(text));
        }
        rec.event_raw(EventKind::DrawTable as u16, 0, StrId::NONE, [9, 0, 1, 1], Some(&format!("{HEADER}\n{}\n", line(0, "null", ""))));
        pump.tick(&mut []).unwrap();
        let path = pump.path().to_owned();
        drop(pump);
        let s = Session::open(&path).unwrap();
        let t = tables(&s);
        assert_eq!(t.len(), 2);
        assert_eq!((t[0].frame, t[0].draws, t[0].lines.len(), t[0].file.as_str()), (7, 2, 3, "x.draws-7.csv"));
        assert_eq!(t[0].suspect_draws(), 1);
        assert_eq!(t[0].shows_counts().get("kept_other"), Some(&1));
        let h = html(&t);
        assert!(h.contains("Frame 7") && h.contains("kept_other") && h.contains("class=\"bad\""));
        assert!(md(&t).contains("frame 9"));
        assert!(html(&[]).is_empty());
    }
}
