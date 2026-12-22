//! Lane rw-lows-worst (2026-12-21): the run's worst frames (the 0.1 % low),
//! each with one cause and its evidence (event `worst_frame`, 405; the
//! report's "Worst frames" section; detector `worst_frames`, 295), and our
//! menus' pictures sent to the card (event `menu_repaint`, 406; detector
//! `menu_repaint`, 296).
//!
//! Why: of the 264 frames of 80 ms or more in the user's city drives 7-10
//! (2026-12-21), 193 (73 %) came while our F1/F11 menu was open, 2.9 % of the
//! frames. In them the card stood 70-80 ms with work queued and nothing timed
//! running (card ~100 ms against ~20, every ~10 frames), MakeResident of new
//! memory on another thread of ours in every one of them (in 2-5 % of the
//! others): the menu's picture is painted at the output's size (3840x2160,
//! 33 MB) and each time it changes it is sent whole through a new upload
//! buffer, a wait of every queue for the system's paging. The rest were the
//! title's own threads late (its busiest thread waiting 50-140 ms on one of
//! its own events), the title held at its present while our line chose and
//! joined, our line slow and the pager.
//!
//! Each frame is classed by [`cause_of`], the same in the engine (the event's
//! cause) and here (older sessions: the frame's columns and `resident_frame`).

use super::{Severity, Verdict, View};
use crate::payload::unpack_u32x2;
use crate::schema::{Col, EventKind, EventRec, FrameRec};
use std::fmt::Write as _;

/// The engine sends `worst_frame` for game frames at least this long (µs).
pub const WORST_US: u64 = 80_000;
/// Rows of the report's section.
pub const ROWS: usize = 20;
/// Frames before a frame whose new memory counts for it (the paging wait
/// lands on the queues' next submissions).
pub const BEFORE: usize = 3;
/// `worst_frame`'s `aux` bits.
pub const AUX_MENU: u16 = 1;
pub const AUX_PARTIAL: u16 = 2;

/// What made a worst frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u16)]
pub enum Cause {
    /// Our menu open, the card standing with new memory made resident.
    MenuCard = 0,
    /// Our menu open, anything else.
    Menu = 1,
    /// The card's time 60 % of the frame or more with new memory made
    /// resident in it or the frames just before.
    CardNewMemory = 2,
    /// The card's time 60 % of the frame or more.
    Card = 3,
    /// The title held at its present for room in our line half the frame.
    Held = 4,
    /// The title asked for its present late (60 % of the frame).
    TitleLate = 5,
    /// Our line worked 70 % of the frame.
    Line = 6,
    /// The pager's commits ([`PAGER_COMMITS`] or more).
    Pager = 7,
    /// Pipelines compiled 30 % of the frame.
    Compile = 8,
    /// The whole process stood half the frame.
    Stall = 9,
    Other = 10,
}

pub const CAUSES: usize = 11;

impl Cause {
    pub const ALL: [Cause; CAUSES] = [
        Cause::MenuCard,
        Cause::Menu,
        Cause::CardNewMemory,
        Cause::Card,
        Cause::Held,
        Cause::TitleLate,
        Cause::Line,
        Cause::Pager,
        Cause::Compile,
        Cause::Stall,
        Cause::Other,
    ];

    pub fn from_code(c: u16) -> Cause {
        Cause::ALL.get(usize::from(c)).copied().unwrap_or(Cause::Other)
    }

    pub fn key(self) -> &'static str {
        [
            "menu_card",
            "menu",
            "card_new_memory",
            "card",
            "held",
            "title_late",
            "line",
            "pager",
            "compile",
            "stall",
            "other",
        ][self as usize]
    }

    pub fn label(self) -> &'static str {
        [
            "our menu open: the card stood on new memory (the menu's picture)",
            "our menu open",
            "the card stood on new memory",
            "the card's work",
            "the title held at its present by our line",
            "the title late (its own threads)",
            "our line slow",
            "the pager's commits",
            "pipelines compiled",
            "the process stalled",
            "other",
        ][self as usize]
    }

    /// The lane that owns it (2026-12-21's lows team).
    pub fn owner(self) -> &'static str {
        [
            "rw-lows-worst (MUD_MENU_PARTIAL)",
            "rw-lows-worst",
            "rw-big (new allocations, paging)",
            "rw-lows-card",
            "rw-lows-line",
            "rw-title",
            "rw-lows-line",
            "rw-big",
            "rw-lows-card",
            "rw-title",
            "-",
        ][self as usize]
    }
}

/// From this many pager commits in a frame the pager is the cause.
pub const PAGER_COMMITS: u64 = 200;

/// A frame's measures (ms; `pager` commits).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Inputs {
    pub frame: f64,
    pub card: f64,
    /// How long after its last present the title asked for this one.
    pub gap: f64,
    pub held: f64,
    pub line: f64,
    /// MakeResident of new memory in the frame and the [`BEFORE`] before.
    pub resident: f64,
    pub menu: bool,
    pub pager: u64,
    pub compile: f64,
    pub stall: f64,
}

/// The cause of a frame with `i`. Pure.
pub fn cause_of(i: &Inputs) -> Cause {
    let f = i.frame;
    if f <= 0.0 {
        return Cause::Other;
    }
    let card = i.card >= 0.6 * f;
    if i.menu {
        return if card && i.resident > 0.0 { Cause::MenuCard } else { Cause::Menu };
    }
    if i.stall >= 0.5 * f {
        Cause::Stall
    } else if i.compile >= 0.3 * f {
        Cause::Compile
    } else if card {
        if i.resident > 0.0 { Cause::CardNewMemory } else { Cause::Card }
    } else if i.held >= 0.5 * f {
        Cause::Held
    } else if i.gap >= 0.6 * f {
        Cause::TitleLate
    } else if i.line >= 0.7 * f {
        Cause::Line
    } else if i.pager >= PAGER_COMMITS {
        Cause::Pager
    } else {
        Cause::Other
    }
}

/// One of the worst frames.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub frame: u64,
    pub us: u64,
    pub inputs: Inputs,
    pub cause: Cause,
    /// The menu known (a `worst_frame` event came with it).
    pub from_event: bool,
    /// KiB of our menus' pictures sent in the frame (event only).
    pub menu_kib: u64,
}

impl Row {
    /// The evidence in words.
    pub fn why(&self) -> String {
        let i = &self.inputs;
        let mut s = format!(
            "card {:.1}, title asked +{:.1} after its last present, held {:.1}, our line {:.1}, new memory made resident {:.1} (this and {BEFORE} before), pager commits {}",
            i.card, i.gap, i.held, i.line, i.resident, i.pager
        );
        if i.compile > 0.0 {
            let _ = write!(s, ", compiled {:.1}", i.compile);
        }
        if i.stall > 0.0 {
            let _ = write!(s, ", stalled {:.1}", i.stall);
        }
        if self.from_event {
            let _ = write!(s, "; menu {}", if i.menu { "open" } else { "closed" });
            if self.menu_kib > 0 {
                let _ = write!(s, ", {} KiB of its picture sent", self.menu_kib);
            }
        } else {
            s.push_str("; menu not noted (no worst_frame event)");
        }
        s
    }
}

fn resident_us(e: &EventRec) -> u64 {
    e.p.iter().map(|&p| unpack_u32x2(p)[1]).sum()
}

/// The `n` worst of the counted frames (`counted[i]`), worst first. Pure.
pub fn worst(frames: &[FrameRec], counted: &[bool], events: &[EventRec], n: usize) -> Vec<Row> {
    let mut idx: Vec<usize> = (0..frames.len()).filter(|&i| counted.get(i).copied().unwrap_or(false)).collect();
    idx.sort_by(|&a, &b| frames[b].get(Col::FrameUs).cmp(&frames[a].get(Col::FrameUs)).then(a.cmp(&b)));
    idx.truncate(n);
    // New memory by frame number; the engine's events by frame number.
    let mut resident: Vec<(u64, u64)> =
        events.iter().filter(|e| e.kind == EventKind::ResidentFrame as u16).map(|e| (u64::from(e.frame), resident_us(e))).collect();
    resident.sort_unstable();
    let mut worst_ev: Vec<&EventRec> = events.iter().filter(|e| e.kind == EventKind::WorstFrame as u16).collect();
    worst_ev.sort_by_key(|e| e.frame);
    let ms = |us: u64| us as f64 / 1000.0;
    idx.into_iter()
        .map(|i| {
            let f = &frames[i];
            let n = f.frame();
            let lo = n.saturating_sub(BEFORE as u64);
            let a = resident.partition_point(|r| r.0 < lo);
            let res: u64 = resident[a..].iter().take_while(|r| r.0 <= n).map(|r| r.1).sum();
            let late_before = if i > 0 { frames[i - 1].get(Col::PresentLateUs) } else { 0 };
            let gap = (f.get(Col::FrameUs) + late_before).saturating_sub(f.get(Col::PresentLateUs));
            let mut inputs = Inputs {
                frame: ms(f.get(Col::FrameUs)),
                card: ms(f.get(Col::CardUs)),
                gap: ms(gap),
                held: ms(f.get(Col::WaitQueueUs)),
                line: ms(f.get(Col::LineWorkUs)),
                resident: ms(res),
                menu: false,
                pager: f.get(Col::PagerCommits),
                compile: ms(f.get(Col::CompileUs)),
                stall: ms(f.get(Col::StallUs)),
            };
            let e = worst_ev.iter().find(|e| u64::from(e.frame) == n);
            let mut menu_kib = 0;
            if let Some(e) = e {
                inputs.menu = e.aux & AUX_MENU != 0;
                inputs.gap = unpack_u32x2(e.p[1])[0] as f64 / 1000.0;
                menu_kib = unpack_u32x2(e.p[3])[0];
            }
            Row { frame: n, us: f.time_us(), cause: cause_of(&inputs), inputs, from_event: e.is_some(), menu_kib }
        })
        .collect()
}

/// Rows per cause, most first.
pub fn by_cause(rows: &[Row]) -> Vec<(Cause, usize)> {
    let mut v: Vec<(Cause, usize)> =
        Cause::ALL.iter().map(|c| (*c, rows.iter().filter(|r| r.cause == *c).count())).filter(|c| c.1 > 0).collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    v
}

fn counted(frames: &[FrameRec]) -> Vec<bool> {
    crate::report::counted_mask(frames)
}

/// Detector `worst_frames` (295): the causes of the run's [`ROWS`] worst
/// frames and their owners; a warning while our menu or new memory made
/// a quarter of them.
pub fn worst_frames(view: &View<'_>) -> Vec<Verdict> {
    if view.online {
        return Vec::new();
    }
    let rows = worst(view.frames, &counted(view.frames), view.events, ROWS);
    let Some(first) = rows.first() else { return Vec::new() };
    if first.inputs.frame * 1000.0 < WORST_US as f64 {
        return Vec::new();
    }
    let causes = by_cause(&rows);
    let menu = rows.iter().filter(|r| r.inputs.menu).count();
    let memory = rows.iter().filter(|r| matches!(r.cause, Cause::MenuCard | Cause::CardNewMemory)).count();
    let n = rows.len();
    let ours = menu.max(memory);
    let severity = if n >= 8 && ours * 4 >= n { Severity::Warning } else { Severity::Info };
    let (top, top_n) = causes[0];
    let mut v = Verdict::new(
        severity,
        format!(
            "The {n} worst frames ({:.0}-{:.0} ms): {top_n} {}; {menu} with our menu open",
            rows[n - 1].inputs.frame,
            first.inputs.frame,
            top.label()
        ),
    );
    let parts: Vec<String> = causes.iter().map(|(c, k)| format!("{} {k} ({})", c.label(), c.owner())).collect();
    v.what = format!("By cause: {}. The report's \"Worst frames\" section lists each with its evidence.", parts.join(", "));
    v.cause = match top {
        Cause::MenuCard | Cause::Menu => {
            "our menu's picture is painted at the output's size and sent whole through a new upload buffer each time it changes: \
             every queue waits for the system's paging"
                .into()
        }
        Cause::CardNewMemory => "new memory made resident: every queue's next submission waits for the system's paging".into(),
        Cause::TitleLate => "the title's own threads (its busiest waiting on its own events)".into(),
        Cause::Held => "our line holds the title at its present (chose and joined, or working)".into(),
        c => c.label().into(),
    };
    v.confidence = 0.6;
    v.frames = (rows.iter().map(|r| r.frame).min().unwrap_or(0), rows.iter().map(|r| r.frame).max().unwrap_or(0));
    if menu > 0 && !view.switch("MUD_MENU_PARTIAL").is_some_and(|s| !crate::says_off(&s)) {
        v.next.push("MUD_MENU_PARTIAL=1: the menus' pictures sent as their changed rectangle through the upload pool".into());
    }
    v.next.push("the F2 recording's frame lines of these frames (hitch cause, busiest's waits, MakeResident by thread)".into());
    v.key = "frame:worst_frames".into();
    vec![v]
}

/// Detector `menu_repaint` (296): our menus' pictures sent whole (event
/// 406); a warning from [`MENU_WHOLE_MB`] MB sent whole.
pub fn menu_repaint(view: &View<'_>) -> Vec<Verdict> {
    let ev: Vec<&EventRec> = view.events_of(EventKind::MenuRepaint).collect();
    if ev.is_empty() {
        return Vec::new();
    }
    let half = |p: usize, h: usize| ev.iter().map(|e| unpack_u32x2(e.p[p])[h]).sum::<u64>();
    let (painted, whole, whole_kib, part_kib) = (half(0, 0), half(0, 1), half(1, 0), half(1, 1));
    let unchanged: u64 = ev.iter().map(|e| e.p[2]).sum();
    let made: u64 = ev.iter().map(|e| e.p[3]).sum();
    let partial = ev.iter().any(|e| e.aux & 1 != 0);
    let severity = if whole_kib >= MENU_WHOLE_MB << 10 && !partial { Severity::Warning } else { Severity::Info };
    let mut v = Verdict::new(
        severity,
        format!("Our menus' pictures painted {painted} times: {:.0} MB sent whole, {:.1} MB as changed rectangles", whole_kib as f64 / 1024.0, part_kib as f64 / 1024.0),
    );
    v.what = format!(
        "{whole} sent whole, {unchanged} painted with no pixel changed (not sent), {made} new upload buffers made for them (each a wait of every queue for the system's paging); MUD_MENU_PARTIAL {}.",
        if partial { "on" } else { "off" }
    );
    v.cause = "the menu's picture is the output's size; each change of what it shows paints it again".into();
    v.confidence = 0.8;
    if let (Some(a), Some(b)) = (ev.first(), ev.last()) {
        v.frames = (u64::from(a.frame), u64::from(b.frame));
    }
    if !partial {
        v.next.push("MUD_MENU_PARTIAL=1".into());
    }
    v.key = "event:menu_repaint".into();
    vec![v]
}

/// From this many MB of menu pictures sent whole the detector warns.
pub const MENU_WHOLE_MB: u64 = 256;

/// The report's section in markdown; empty without a frame of [`WORST_US`].
pub fn section_md(rows: &[Row]) -> String {
    let mut o = String::new();
    if rows.first().is_none_or(|r| r.inputs.frame * 1000.0 < WORST_US as f64) {
        return o;
    }
    let _ = writeln!(o, "## Worst frames\n");
    let parts: Vec<String> = by_cause(rows).iter().map(|(c, k)| format!("{} {k} ({})", c.label(), c.owner())).collect();
    let _ = writeln!(o, "{}\n", parts.join(" · "));
    let _ = writeln!(o, "| frame | time | ms | cause | owner | evidence (ms) |");
    let _ = writeln!(o, "|---|---|---|---|---|---|");
    for r in rows {
        let _ = writeln!(
            o,
            "| {} | {} | {:.1} | {} | {} | {} |",
            r.frame,
            crate::report::clock(r.us as f64 / 1e6),
            r.inputs.frame,
            r.cause.label(),
            r.cause.owner(),
            r.why().replace('|', "/")
        );
    }
    o.push('\n');
    o
}

/// The report's section in HTML; empty without a frame of [`WORST_US`].
pub fn section_html(rows: &[Row]) -> String {
    use crate::report::html::esc;
    let mut o = String::new();
    if rows.first().is_none_or(|r| r.inputs.frame * 1000.0 < WORST_US as f64) {
        return o;
    }
    o.push_str("<section id=\"worst\"><h2>Worst frames</h2>");
    let parts: Vec<String> = by_cause(rows).iter().map(|(c, k)| format!("{} {k} ({})", c.label(), c.owner())).collect();
    let _ = write!(o, "<p class=\"sub\">The {} slowest game frames (the 0.1 % low's). {}</p>", rows.len(), esc(&parts.join(" · ")));
    o.push_str("<table><tr><th class=\"n\">frame</th><th>time</th><th class=\"n\">ms</th><th>cause</th><th>owner</th><th>evidence (ms)</th></tr>");
    for r in rows {
        let _ = write!(
            o,
            "<tr><td class=\"n\">{}</td><td>{}</td><td class=\"n\">{:.1}</td><td>{}</td><td class=\"sub\">{}</td><td class=\"sub\">{}</td></tr>",
            r.frame,
            crate::report::clock(r.us as f64 / 1e6),
            r.inputs.frame,
            esc(r.cause.label()),
            esc(r.cause.owner()),
            esc(&r.why())
        );
    }
    o.push_str("</table></section>");
    o
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::payload::pack_u32x2;

    fn frame(n: u64, ms: u64, card: u64) -> FrameRec {
        let mut f = FrameRec::ZERO;
        f.set(Col::Frame, n);
        f.set(Col::TimeUs, n * 20_000);
        f.set(Col::FrameUs, ms * 1000);
        f.set(Col::CardUs, card * 1000);
        f.set(Col::Draws, 8000);
        f
    }

    /// A real session's section (`BB_WORST_SESSION=<path to session-N.bb>`,
    /// `--ignored --nocapture`).
    #[test]
    #[ignore]
    fn a_real_sessions_worst_frames() {
        let Ok(path) = std::env::var("BB_WORST_SESSION") else { return };
        let s = crate::read::Session::open(std::path::Path::new(&path)).unwrap();
        let rows = worst(s.frames(), &counted(s.frames()), s.events(), ROWS);
        println!("{}", section_md(&rows));
    }

    #[test]
    fn frames_are_classed_by_their_limit() {
        let i = Inputs { frame: 100.0, card: 95.0, resident: 10.0, ..Default::default() };
        assert_eq!(cause_of(&i), Cause::CardNewMemory);
        assert_eq!(cause_of(&Inputs { menu: true, ..i }), Cause::MenuCard);
        assert_eq!(cause_of(&Inputs { resident: 0.0, ..i }), Cause::Card);
        assert_eq!(cause_of(&Inputs { menu: true, card: 10.0, ..i }), Cause::Menu);
        // Drive 10 frame 17720: held 166 of 177.
        assert_eq!(cause_of(&Inputs { frame: 177.1, card: 17.4, gap: 30.6, held: 166.1, line: 15.6, ..Default::default() }), Cause::Held);
        // Frame 13965: the title asked 136 ms after its last present.
        assert_eq!(cause_of(&Inputs { frame: 139.2, card: 28.3, gap: 136.1, held: 10.9, line: 20.9, ..Default::default() }), Cause::TitleLate);
        assert_eq!(cause_of(&Inputs { frame: 90.0, card: 10.0, gap: 20.0, line: 80.0, ..Default::default() }), Cause::Line);
        assert_eq!(cause_of(&Inputs { frame: 90.0, pager: 600, ..Default::default() }), Cause::Pager);
        assert_eq!(cause_of(&Inputs::default()), Cause::Other);
        assert_eq!(Cause::from_code(99), Cause::Other);
        for c in Cause::ALL {
            assert_eq!(Cause::from_code(c as u16), c);
        }
    }

    #[test]
    fn the_worst_come_first_with_their_new_memory_and_menu() {
        let mut frames: Vec<FrameRec> = (1..=60).map(|n| frame(n, 20, 18)).collect();
        frames[29] = frame(30, 100, 95);
        frames[44] = frame(45, 150, 140);
        let counted = vec![true; frames.len()];
        let res = EventRec { id: 1, us: 0, frame: 28, kind: EventKind::ResidentFrame as u16, aux: 0, text: 0, thread: 1, p: [0, 0, pack_u32x2(1, 9_000), 0] };
        let menu = EventRec {
            id: 2,
            us: 0,
            frame: 45,
            kind: EventKind::WorstFrame as u16,
            aux: AUX_MENU,
            text: 0,
            thread: 1,
            p: [0, pack_u32x2(20_000, 0), 0, pack_u32x2(32_400, 3)],
        };
        let rows = worst(&frames, &counted, &[res, menu], 3);
        assert_eq!(rows.iter().map(|r| r.frame).collect::<Vec<_>>(), vec![45, 30, 1]);
        assert_eq!(rows[0].cause, Cause::Menu, "no new memory near frame 45");
        assert_eq!(rows[0].menu_kib, 32_400);
        assert_eq!(rows[1].cause, Cause::CardNewMemory);
        assert!((rows[1].inputs.resident - 9.0).abs() < 1e-9);
        assert!(rows[1].why().contains("menu not noted"));
        let md = section_md(&rows);
        assert!(md.contains("## Worst frames") && md.contains("| 45 |"));
        assert!(section_html(&rows).contains("<section id=\"worst\">"));
        assert!(section_md(&worst(&frames[..20], &counted[..20], &[], 3)).is_empty(), "nothing of 80 ms");
    }
}
