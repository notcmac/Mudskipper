//! The cars / stale data lane's detectors (2026-12-18, Stage 2):
//!
//! - `car_stale_black` ([`black_blocks_vs_stale_reads`]): the image
//!   detector's flat black blocks set against the reads too early of car and
//!   depth / shadow programs (the GPU crate's `host::early`,
//!   `MUD_EARLY_READS=2`) within [`NEAR`] frames, with the base rate (how
//!   much of the run lies that near such a read anyway) and the F4 marks.
//!   The drives of 2026-12-18 had both black-block clusters just before the
//!   two black-car marks, and the car programs' stale reads bunched there.
//! - `shared_forwards` ([`forwards`]): what `MUD_SHADER_WRITES_SHARED`
//!   forwarded, by holder (the lane's event [`HOLDER_TALLY`]), and the writes
//!   it left with no holder or only the writer holding them
//!   ([`SKIPPED_WRITE`]).
//!
//! Reader programs are named from the armed frames' draw tables
//! ([`Names`]: the `shaders` column's hashes → the `program` column), so a
//! reader logged as `[mesh 29f7…, pixel 19ac…]` reads as its program.

use super::image::{Anomaly, Kind};
use super::{Severity, Source, Step, Verdict, View};
use crate::schema::{EventKind, EventRec, StrId};
use std::collections::{BTreeMap, HashMap};

/// Frames either side of a black block a stale read is counted near it.
pub const NEAR: u64 = 150;
/// Black blocks this many frames apart or closer are one cluster.
pub const CLUSTER_GAP: u64 = 30;
/// The lane's event codes (the GPU crate's `host::shared_writes`; reserved
/// range `reserved_events::CARS`): forwards by holder over a log line (`p`:
/// title start, length, forwards, bytes; `aux`: the mode), and a write left
/// with no holder (why 5) or only the writer holding it (why 6) (`p`:
/// start, length, why, the writer copy's title start).
pub const HOLDER_TALLY: u16 = 100;
pub const SKIPPED_WRITE: u16 = 101;
/// `aux` bit of [`HOLDER_TALLY`]: the holder is a loose window (a copy of
/// title memory outside buffers, `MUD_SHADER_WRITES_SHARED=3`); of
/// [`SKIPPED_WRITE`]: windows were looked at too. The mode is `aux & 0xFF`
/// (lane cars-2c, 2026-12-18).
pub const WINDOW: u16 = 0x100;

/// Program names by the hashes of their shaders, from the draw tables.
#[derive(Default)]
pub struct Names {
    /// (sorted hashes, program).
    by: Vec<(Vec<String>, String)>,
}

/// The hex hashes (8 or more hex digits) in `text`, sorted.
pub fn hashes(text: &str) -> Vec<String> {
    let mut v: Vec<String> = text
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| t.len() >= 8 && t.chars().all(|c| c.is_ascii_hexdigit()))
        .map(str::to_ascii_lowercase)
        .collect();
    v.sort();
    v.dedup();
    v
}

impl Names {
    /// From a session's draw tables (none online or without a session).
    pub fn of(view: &View<'_>) -> Names {
        let Source::Session(s) = view.source else {
            return Names::default();
        };
        let mut seen: HashMap<Vec<String>, String> = HashMap::new();
        for t in crate::report::attr::tables(s) {
            for l in &t.lines {
                let program = crate::report::attr::get(l, "program");
                let h = hashes(crate::report::attr::get(l, "shaders"));
                if !program.is_empty() && !h.is_empty() {
                    seen.entry(h).or_insert_with(|| program.to_owned());
                }
            }
        }
        Names::from_pairs(seen)
    }

    /// From (hashes, program) pairs. Pure.
    pub fn from_pairs(pairs: impl IntoIterator<Item = (Vec<String>, String)>) -> Names {
        let mut by: Vec<(Vec<String>, String)> = pairs.into_iter().collect();
        by.sort();
        Names { by }
    }

    /// The program of a reader named by its shaders' hashes: the one whose
    /// hashes are the same, else the first that holds them all.
    pub fn program(&self, reader: &str) -> Option<&str> {
        let h = hashes(reader);
        if h.is_empty() {
            return None;
        }
        self.by
            .iter()
            .find(|(k, _)| *k == h)
            .or_else(|| self.by.iter().find(|(k, _)| h.iter().all(|x| k.contains(x))))
            .map(|(_, p)| p.as_str())
    }

    /// `reader` with its program in front when known: "Program [mesh …]".
    pub fn rename(&self, reader: String) -> String {
        match self.program(&reader) {
            Some(p) if !reader.contains(p) => format!("{p} {reader}"),
            _ => reader,
        }
    }
}

/// What a reader program is, for the cross-check: a car's, a depth or
/// shadow pass's, or neither.
pub fn reader_class(name: &str) -> Option<&'static str> {
    const CAR: &[&str] = &["Vehicle", "TransformSkin"];
    const DEPTH: &[&str] = &["DepthPyramid", "PositionOnly", "CascadeShadows", "ShadowRays"];
    if CAR.iter().any(|k| name.contains(k)) {
        Some("car")
    } else if DEPTH.iter().any(|k| name.contains(k)) {
        Some("depth")
    } else {
        None
    }
}

/// The reader of a ReadTooEarly event, named.
fn reader(view: &View<'_>, names: &Names, e: &EventRec) -> String {
    let r = view.string(StrId(e.text)).filter(|n| !n.is_empty()).map_or_else(|| format!("program {:016x}", e.p[3]), str::to_owned);
    names.rename(r)
}

/// Black blocks clustered: (first frame, last frame, blocks, first µs).
fn clusters(black: &[Anomaly]) -> Vec<(u64, u64, u64, u64)> {
    let mut out: Vec<(u64, u64, u64, u64)> = Vec::new();
    for a in black {
        match out.last_mut() {
            Some(c) if a.frame <= c.1 + CLUSTER_GAP => {
                c.1 = c.1.max(a.frame);
                c.2 += 1;
            }
            _ => out.push((a.frame, a.frame, 1, a.us)),
        }
    }
    out
}

/// The game's frames (loading and UI-only ones left out), in order.
fn game_frames(view: &View<'_>) -> Vec<u64> {
    let mut g: Vec<u64> = view
        .frames
        .iter()
        .filter(|f| f.get(crate::schema::Col::Flags) & crate::schema::flags::LOADING == 0)
        .map(|f| f.frame())
        .collect();
    g.sort_unstable();
    g
}

/// The part of `frames` lying within [`NEAR`] of one of `at` (both sorted).
fn covered_of(at: &[u64], frames: &[u64]) -> f64 {
    if frames.is_empty() {
        return 0.0;
    }
    let near = frames
        .iter()
        .filter(|&&f| {
            let i = at.partition_point(|&a| a < f.saturating_sub(NEAR));
            at.get(i).is_some_and(|&a| a <= f + NEAR)
        })
        .count();
    near as f64 / frames.len() as f64
}

/// The part of frames `lo..=hi` lying within [`NEAR`] of one of `at` (sorted).
fn covered(at: &[u64], lo: u64, hi: u64) -> f64 {
    if hi < lo {
        return 0.0;
    }
    let (mut n, mut end) = (0u64, None::<u64>);
    for &f in at {
        let (a, b) = (f.saturating_sub(NEAR).max(lo), (f + NEAR).min(hi));
        let a = end.map_or(a, |e| a.max(e + 1));
        if b >= a {
            n += b - a + 1;
            end = Some(b);
        }
    }
    n as f64 / (hi - lo + 1) as f64
}

/// `car_stale_black`: see the file.
pub fn black_blocks_vs_stale_reads(view: &View<'_>) -> Vec<Verdict> {
    let names = Names::of(view);
    judge(view, |e| reader(view, &names, e), !names.by.is_empty())
}

/// [`black_blocks_vs_stale_reads`] with readers named by `reader_of`
/// (`named`: from draw tables).
fn judge(view: &View<'_>, reader_of: impl Fn(&EventRec) -> String, named: bool) -> Vec<Verdict> {
    let mut black: Vec<Anomaly> = view.events.iter().filter_map(Anomaly::from_event).filter(|a| a.kind == Kind::Black).collect();
    black.sort_by_key(|a| a.frame);
    let marks: Vec<&EventRec> = view.events_of(EventKind::Mark).collect();
    let early: Vec<&EventRec> = view.events_of(EventKind::ReadTooEarly).filter(|e| e.aux & super::early::HANDLED == 0).collect();
    if black.is_empty() && marks.is_empty() {
        return Vec::new();
    }
    // The car and depth readers' stale reads: (frame, class, reader).
    let mut hits: Vec<(u64, &'static str, String, &EventRec)> = Vec::new();
    for e in &early {
        let r = reader_of(e);
        if let Some(class) = reader_class(&r) {
            hits.push((u64::from(e.frame), class, r, e));
        }
    }
    hits.sort_by_key(|h| h.0);
    let at: Vec<u64> = hits.iter().map(|h| h.0).collect();
    let near = |f: u64| hits.iter().filter(move |h| h.0.abs_diff(f) <= NEAR);
    let mut out = Vec::new();
    let groups = clusters(&black);
    if !groups.is_empty() {
        let lo = view.frames.first().map_or_else(|| black[0].frame.min(at.first().copied().unwrap_or(u64::MAX)), |f| f.frame());
        let hi = view.frames.last().map_or_else(|| black[black.len() - 1].frame.max(at.last().copied().unwrap_or(0)), |f| f.frame());
        // (Lane tex-late, 2026-12-19: over the game's frames alone. Over the
        // whole run the loading and menu frames, which have no such reads, made
        // the base 37% in session 1797640048 where the reads came 10.6 a game
        // frame, so near every game frame, and all 39 clusters "lined up".)
        let game = game_frames(view);
        let base = if game.is_empty() { covered(&at, lo, hi) } else { covered_of(&at, &game) };
        let with: Vec<&(u64, u64, u64, u64)> = groups.iter().filter(|c| hits.iter().any(|h| h.0 + NEAR >= c.0 && h.0 <= c.1 + NEAR)).collect();
        let share = with.len() as f64 / groups.len() as f64;
        let lined_up = !early.is_empty() && share >= 0.5 && share > base * 1.5;
        let mut v = Verdict::new(
            if lined_up { Severity::Problem } else { Severity::Info },
            if lined_up {
                format!("black blocks line up with stale car / depth reads ({} of {} clusters)", with.len(), groups.len())
            } else {
                format!("black blocks not lined up with stale car / depth reads ({} of {} clusters)", with.len(), groups.len())
            },
        );
        v.what = format!(
            "{} flat black blocks in {} clusters; {} of them have a stale read by a car or depth / shadow program within {NEAR} frames \
             ({:.0}%), against {:.0}% of the run's frames that near one anyway; {} such reads in all",
            black.len(),
            groups.len(),
            with.len(),
            share * 100.0,
            base * 100.0,
            hits.len()
        );
        v.cause = if lined_up {
            "the car and depth passes read GPU-written instances / transforms through a host copy before the write landed \
             (the same defect as the black and invisible cars)"
                .into()
        } else if early.is_empty() {
            "not known: no reads too early were recorded".into()
        } else {
            "the black blocks have another cause (a texture or a pass's output), or the reads near them were handled".into()
        };
        v.confidence = if lined_up { (0.5 + (share - base) / 2.0).clamp(0.5, 0.9) as f32 } else { 0.4 };
        let (first, last) = (groups[0], groups[groups.len() - 1]);
        v.frames = (first.0, last.1);
        v.us = (first.3, black[black.len() - 1].us);
        for c in groups.iter().take(12) {
            let mut by: BTreeMap<&str, u64> = BTreeMap::new();
            for h in hits.iter().filter(|h| h.0 + NEAR >= c.0 && h.0 <= c.1 + NEAR) {
                *by.entry(h.2.as_str()).or_default() += 1;
            }
            let mut by: Vec<(&str, u64)> = by.into_iter().collect();
            by.sort_by_key(|b| std::cmp::Reverse(b.1));
            let text = if by.is_empty() {
                "none".to_owned()
            } else {
                by.iter().take(4).map(|(r, n)| format!("{r} ({n}x)")).collect::<Vec<_>>().join(", ")
            };
            v.steps.push(Step {
                us: c.3,
                frame: c.0,
                text: format!("black blocks frames {}-{} ({}); stale car / depth reads within {NEAR}: {text}", c.0, c.1, c.2),
            });
        }
        if early.is_empty() {
            v.missing.push("read_too_early events: run with MUD_EARLY_READS=2 to name the passes reading stale data".into());
        }
        if !named {
            v.missing.push("a draw table (F4) to name reader programs from their shaders' hashes".into());
        }
        if lined_up {
            v.next.push("MUD_SHADER_WRITES_SHARED=3 (with MUD_EARLY_READS=2): forwards each write into every title buffer's copy and every loose window that holds it".into());
        }
        v.key = "car_stale_black:clusters".into();
        out.push(v);
    }
    // Each mark (F4): the car / depth stale reads in the NEAR frames before it.
    let named: Vec<(u64, BTreeMap<&str, u64>, &EventRec)> = marks
        .iter()
        .map(|m| {
            let f = u64::from(m.frame);
            let mut by: BTreeMap<&str, u64> = BTreeMap::new();
            for h in near(f).filter(|h| h.0 <= f) {
                *by.entry(h.2.as_str()).or_default() += 1;
            }
            (f, by, *m)
        })
        .collect();
    if named.iter().any(|m| !m.1.is_empty()) {
        let n: u64 = named.iter().map(|m| m.1.values().sum::<u64>()).sum();
        let mut v = Verdict::new(Severity::Warning, format!("{n} stale car / depth reads just before the marks"));
        v.what = format!("in the {NEAR} frames before {} marks (F4), reads too early by car or depth / shadow programs", named.len());
        v.cause = "GPU-written data read through a host copy before the write landed, where the player saw something wrong".into();
        v.confidence = 0.6;
        for (f, by, m) in &named {
            let mut by: Vec<(&&str, &u64)> = by.iter().collect();
            by.sort_by_key(|b| std::cmp::Reverse(*b.1));
            let text: Vec<String> = by.iter().take(5).map(|(r, n)| format!("{r} ({n}x)")).collect();
            v.steps.push(Step {
                us: m.us,
                frame: *f,
                text: format!("mark at frame {f}: {}", if text.is_empty() { "none".into() } else { text.join(", ") }),
            });
            v.events.push(m.id);
        }
        v.frames = (named[0].0, named[named.len() - 1].0);
        v.us = (named[0].2.us, named[named.len() - 1].2.us);
        v.key = "car_stale_black:marks".into();
        out.push(v);
    }
    out
}

/// `shared_forwards`: see the file.
pub fn forwards(view: &View<'_>) -> Vec<Verdict> {
    let tallies: Vec<&EventRec> = view.events.iter().filter(|e| e.kind == HOLDER_TALLY).collect();
    let skipped: Vec<&EventRec> = view.events.iter().filter(|e| e.kind == SKIPPED_WRITE).collect();
    if tallies.is_empty() && skipped.is_empty() {
        return Vec::new();
    }
    let mut by: BTreeMap<(u64, u64, bool), (u64, u64)> = BTreeMap::new();
    for e in &tallies {
        let t = by.entry((e.p[0], e.p[1], e.aux & WINDOW != 0)).or_default();
        t.0 += e.p[2];
        t.1 += e.p[3];
    }
    let mut holders: Vec<((u64, u64, bool), (u64, u64))> = by.into_iter().collect();
    holders.sort_by_key(|h| std::cmp::Reverse(h.1.0));
    // Title buffers' copies against loose windows (lane cars-2c): holders,
    // forwards, bytes.
    let part = |window: bool| {
        let h: Vec<_> = holders.iter().filter(|h| h.0.2 == window).collect();
        (h.len(), h.iter().map(|x| x.1.0).sum::<u64>(), h.iter().map(|x| x.1.1).sum::<u64>())
    };
    let ((bh, bn, bb), (wh, wn, wb)) = (part(false), part(true));
    let (no_holder, writer) = (skipped.iter().filter(|e| e.p[2] == 5).count(), skipped.iter().filter(|e| e.p[2] == 6).count());
    let mode = tallies.iter().chain(&skipped).map(|e| e.aux & 0xFF).max().unwrap_or(0);
    let mut v = Verdict::new(
        if skipped.is_empty() { Severity::Info } else { Severity::Warning },
        format!("shader writes forwarded into {} host copies (MUD_SHADER_WRITES_SHARED={mode})", holders.len()),
    );
    let top: Vec<String> =
        holders
            .iter()
            .take(6)
            .map(|((s, l, w), (n, b))| format!("{}{s:#x}+{l:#x}: {n} forwards, {:.1} KB", if *w { "window " } else { "" }, *b as f64 / 1024.0))
            .collect();
    v.what = format!(
        "forwards by holder: {}; writes left (samples, at most 20 a second): {no_holder} with no holder, {writer} held only by the writer; \
         title buffers: {bn} forwards into {bh} copies, {:.1} KB; loose windows: {wn} forwards into {wh} windows, {:.1} KB",
        if top.is_empty() { "none".into() } else { top.join("; ") },
        bb as f64 / 1024.0,
        wb as f64 / 1024.0,
    );
    v.cause = "what shaders write through one host copy is copied on the card into the copies readers use".into();
    v.confidence = 0.9;
    for e in skipped.iter().take(8) {
        v.steps.push(Step {
            us: e.us,
            frame: e.frame.into(),
            text: format!(
                "write {:#x}+{:#x} left: {} (writer's copy at {:#x})",
                e.p[0],
                e.p[1],
                if e.p[2] == 5 { "no holder" } else { "holder is the writer" },
                e.p[3]
            ),
        });
        v.events.push(e.id);
    }
    if let (Some(a), Some(b)) = (tallies.iter().chain(&skipped).min_by_key(|e| e.us), tallies.iter().chain(&skipped).max_by_key(|e| e.us)) {
        v.frames = (a.frame.into(), b.frame.into());
        v.us = (a.us, b.us);
    }
    if mode < 3 && writer + no_holder > 0 {
        v.next.push(
            "MUD_SHADER_WRITES_SHARED=3 finds every title buffer's copy and every loose window holding the bytes, past the writer's own"
                .into(),
        );
    }
    v.key = "shared_forwards".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::image::Rect;
    use crate::schema::{Col, FrameRec};

    fn frames(n: u64) -> Vec<FrameRec> {
        (0..n)
            .map(|i| {
                let mut f = FrameRec::ZERO;
                f.set(Col::Frame, i + 1);
                f.set(Col::TimeUs, (i + 1) * 16_000);
                f
            })
            .collect()
    }

    fn black(id: u64, frame: u64) -> EventRec {
        let a = Anomaly {
            frame,
            us: frame * 16_000,
            kind: Kind::Black,
            lasts: 1,
            cell: Rect { x: 30, y: 30, w: 30, h: 30 },
            cells: 1,
            colour: [0, 0, 0],
            score: 0.8,
        };
        EventRec { id, us: frame * 16_000, frame: frame as u32, kind: EventKind::ImageAnomaly as u16, p: a.payload(), ..EventRec::default() }
    }

    fn early(id: u64, frame: u64, program: u64) -> EventRec {
        EventRec { id, us: frame * 16_000, frame: frame as u32, kind: EventKind::ReadTooEarly as u16, aux: 2, p: [1, 2, 3, program], ..EventRec::default() }
    }

    fn run(f: &[FrameRec], e: &[EventRec]) -> Vec<Verdict> {
        black_blocks_vs_stale_reads(&View { frames: f, events: e, history: &[], source: Source::None, online: false })
    }

    #[test]
    fn hashes_are_found_and_programs_named() {
        assert_eq!(hashes("[mesh 29f7805ffefc2e63, pixel 19acd330dacc8f32]"), vec!["19acd330dacc8f32", "29f7805ffefc2e63"]);
        assert_eq!(hashes("ms:29F7805FFEFC2E63|ps:19acd330dacc8f32"), vec!["19acd330dacc8f32", "29f7805ffefc2e63"]);
        let names = Names::from_pairs([
            (hashes("ms:29f7805ffefc2e63|ps:19acd330dacc8f32"), "MSR_VS_TransformSkinD + PS_VehicleLivery".to_owned()),
            (hashes("cs:0aa7934094794dbf"), "CS_Something".to_owned()),
        ]);
        assert_eq!(names.program("[mesh 29f7805ffefc2e63, pixel 19acd330dacc8f32]"), Some("MSR_VS_TransformSkinD + PS_VehicleLivery"));
        assert_eq!(names.program("[mesh 29f7805ffefc2e63]"), Some("MSR_VS_TransformSkinD + PS_VehicleLivery"), "a subset");
        assert_eq!(names.program("[compute 1111111111111111]"), None);
        assert!(names.rename("[compute 0aa7934094794dbf]".into()).starts_with("CS_Something ["));
        assert_eq!(reader_class("MSR_VS_TransformSkin_PositionOnly"), Some("car"));
        assert_eq!(reader_class("CS_DepthPyramid2"), Some("depth"));
        assert_eq!(reader_class("CS_PackInstances"), None);
    }

    #[test]
    fn nothing_without_black_blocks_or_marks() {
        assert!(run(&frames(100), &[early(1, 10, 7)]).is_empty());
    }

    /// Unnamed readers (no strings, no tables) are no car or depth reads:
    /// the blocks are said not to line up, with what is missing.
    #[test]
    fn black_blocks_without_named_reads_are_info() {
        let v = run(&frames(2000), &[black(1, 500), black(2, 510), black(3, 1500), early(4, 495, 7)]);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("0 of 2 clusters"), "{}", v[0].title);
        assert!(v[0].missing.iter().any(|m| m.contains("draw table")), "{:?}", v[0].missing);
    }

    /// The drive's pattern: both black clusters with car reads just before,
    /// car reads rare elsewhere; the mark names the car reader.
    #[test]
    fn black_blocks_near_car_reads_are_a_problem() {
        let f = frames(40_000);
        let mark = EventRec { id: 20, us: 36_066 * 16_000, frame: 36_066, kind: EventKind::Mark as u16, ..EventRec::default() };
        let e = [
            early(1, 35_950, 7),
            early(2, 35_990, 7),
            black(3, 36_000),
            black(4, 36_010),
            early(5, 39_150, 8),
            black(6, 39_200),
            early(7, 10_000, 9),
            mark,
        ];
        let name = |e: &EventRec| match e.p[3] {
            7 => "MSR_VS_TransformSkinD_DetailMapsOff_NoDeform + PS_VehicleLivery".to_owned(),
            8 => "CS_DepthPyramid2".to_owned(),
            _ => "CS_PackInstances".to_owned(),
        };
        let v = judge(&View { frames: &f, events: &e, history: &[], source: Source::None, online: false }, name, true);
        assert_eq!(v.len(), 2, "{v:?}");
        assert_eq!(v[0].severity, Severity::Problem);
        assert!(v[0].title.contains("2 of 2 clusters"), "{}", v[0].title);
        assert!(v[0].steps[0].text.contains("PS_VehicleLivery (2x)"), "{}", v[0].steps[0].text);
        assert!(v[0].steps[1].text.contains("CS_DepthPyramid2 (1x)"), "{}", v[0].steps[1].text);
        assert!(v[1].steps[0].text.contains("mark at frame 36066") && v[1].steps[0].text.contains("PS_VehicleLivery"), "{}", v[1].steps[0].text);
    }

    /// Lane tex-late (session 1797640048): car reads near every game frame,
    /// many loading frames before them: the base is the game frames', so the
    /// blocks do not "line up" with what is everywhere.
    #[test]
    fn reads_near_every_game_frame_line_up_with_nothing() {
        let mut f = frames(3000);
        for r in &mut f[..2000] {
            r.set(crate::schema::Col::Flags, crate::schema::flags::LOADING);
        }
        let mut e: Vec<EventRec> = (2000..3000)
            .step_by(50)
            .map(|fr| early(fr, fr, 7))
            .collect();
        e.extend([black(1, 2300), black(2, 2700)]);
        let name = |_: &EventRec| "PS_VehicleLivery".to_owned();
        let v = judge(
            &View {
                frames: &f,
                events: &e,
                history: &[],
                source: Source::None,
                online: false,
            },
            name,
            true,
        );
        assert_eq!(v[0].severity, Severity::Info, "{}", v[0].what);
        assert!(
            v[0].title.contains("not lined up") && v[0].title.contains("2 of 2"),
            "{}",
            v[0].title
        );
        assert_eq!(covered_of(&[10, 500], &[5, 200, 400, 600]), 0.75);
    }

    #[test]
    fn clusters_and_coverage() {
        let a = |frame| Anomaly { frame, us: 0, kind: Kind::Black, lasts: 1, cell: Rect::default(), cells: 1, colour: [0; 3], score: 1.0 };
        let c = clusters(&[a(100), a(120), a(149), a(400)]);
        assert_eq!(c.iter().map(|c| (c.0, c.1, c.2)).collect::<Vec<_>>(), vec![(100, 149, 3), (400, 400, 1)]);
        // One read at 1000 covers 301 frames of 1..=10000.
        assert!((covered(&[1000], 1, 10_000) - 301.0 / 10_000.0).abs() < 1e-9);
        assert!((covered(&[1000, 1100], 1, 10_000) - 401.0 / 10_000.0).abs() < 1e-9, "overlaps counted once");
    }

    #[test]
    fn forwards_by_holder_are_summed() {
        let t = |id, s, n| EventRec { id, kind: HOLDER_TALLY, aux: 2, p: [s, 0x400000, n, n * 64], ..EventRec::default() };
        let s = EventRec { id: 9, kind: SKIPPED_WRITE, aux: 1, p: [0xe2d0cd000, 0x1eb0, 6, 0xe2d0cd000], ..EventRec::default() };
        let e = [t(1, 0xe2d000000, 5), t(2, 0xdc5900000, 9), t(3, 0xe2d000000, 7), s];
        let v = forwards(&View { frames: &[], events: &e, history: &[], source: Source::None, online: false });
        assert_eq!(v.len(), 1);
        assert!(v[0].what.starts_with("forwards by holder: 0xe2d000000+0x400000: 12 forwards"), "{}", v[0].what);
        assert!(v[0].what.contains("1 held only by the writer") && v[0].steps[0].text.contains("holder is the writer"), "{}", v[0].what);
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].next.iter().any(|n| n.contains("MUD_SHADER_WRITES_SHARED=3")), "{:?}", v[0].next);
    }

    /// Mode 3 (lane cars-2c): forwards into loose windows are told apart
    /// from those into title buffers' copies, the mode read from `aux`'s
    /// low byte.
    #[test]
    fn window_forwards_are_shown_apart() {
        let t = |id, s, n, aux| EventRec { id, kind: HOLDER_TALLY, aux, p: [s, 0x400000, n, n * 1024], ..EventRec::default() };
        let e = [t(1, 0xe2d000000, 80, 3 | WINDOW), t(2, 0xdc5900000, 9, 3), t(3, 0xe2d000000, 8, 3 | WINDOW)];
        let v = forwards(&View { frames: &[], events: &e, history: &[], source: Source::None, online: false });
        assert!(v[0].title.ends_with("(MUD_SHADER_WRITES_SHARED=3)"), "{}", v[0].title);
        assert!(v[0].what.starts_with("forwards by holder: window 0xe2d000000+0x400000: 88 forwards"), "{}", v[0].what);
        assert!(v[0].what.contains("title buffers: 9 forwards into 1 copies, 9.0 KB; loose windows: 88 forwards into 1 windows, 88.0 KB"), "{}", v[0].what);
        assert!(v[0].next.is_empty() && v[0].severity == Severity::Info);
    }
}
