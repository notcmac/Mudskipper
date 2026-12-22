//! Cases (2026-12-18): a folder with everything the black box held around
//! one moment, written while the game runs, so a problem can be looked at
//! without the whole session.
//!
//! A case opens on F4 (the mark path: [`request_mark`]) or by itself when an
//! online [`EventKind::Verdict`] of severity Problem or worse is recorded
//! (`MUD_BB_AUTO_CASES`, on; at most one automatic case every
//! [`AUTO_GAP_US`]). The `mud-bb` thread waits for the after-window
//! (`MUD_BB_CASE_AFTER`, 5 s), then from [`crate::snapshot`] writes
//! `<dir>/<session>.cases/case-<n>/`:
//! - `case.bb`: every frame record and event from `MUD_BB_CASE_BEFORE` (10 s)
//!   before to the after-window's end, in the session format (open it with
//!   [`crate::read::Session::open`] or `mudskipper report <case.bb>`);
//! - `case.md`: first line a plain title (what is wrong), then the verdicts
//!   in the window, its top hitches and its texture problems.
//!
//! The game is never made to wait: F4 only queues a request (a short lock);
//! the snapshot and the files are made on `mud-bb`. Marks are queued, never
//! refused (up to [`MAX_PENDING`] waiting).

use crate::detect::{self, Severity, Verdict};
use crate::report::Cause;
use crate::schema::{Col, EventKind, EventRec, FrameRec, StrId};
use crate::store::{Header, SessionWriter};
use crate::{Snapshot, Tick};
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// At most one automatic case in this long (2 minutes).
pub const AUTO_GAP_US: u64 = 120_000_000;
/// Requests waiting for their after-window at most (more F4s are dropped).
pub const MAX_PENDING: usize = 64;

/// How cases are made (`CaseConfig::from_env`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CaseConfig {
    /// `MUD_BB_CASE_BEFORE`: seconds before the moment (10; 1 to 120).
    pub before_us: u64,
    /// `MUD_BB_CASE_AFTER`: seconds after it (5; 0 to 60).
    pub after_us: u64,
    /// `MUD_BB_AUTO_CASES`: a case for each online verdict of severity
    /// Problem or worse (on; `0`/`off`/`false`/`no`: F4 only).
    pub auto: bool,
    /// Between automatic cases at least this long ([`AUTO_GAP_US`]).
    pub auto_gap_us: u64,
}

impl Default for CaseConfig {
    fn default() -> CaseConfig {
        CaseConfig { before_us: 10_000_000, after_us: 5_000_000, auto: true, auto_gap_us: AUTO_GAP_US }
    }
}

impl CaseConfig {
    /// The defaults with the `MUD_BB_CASE_BEFORE`, `MUD_BB_CASE_AFTER` and
    /// `MUD_BB_AUTO_CASES` switches.
    pub fn from_env() -> CaseConfig {
        let var = |n: &str| std::env::var(n).ok();
        CaseConfig::from_values(
            var("MUD_BB_CASE_BEFORE").as_deref(),
            var("MUD_BB_CASE_AFTER").as_deref(),
            var("MUD_BB_AUTO_CASES").as_deref(),
        )
    }

    /// [`CaseConfig::from_env`] from the switches' values (`None`: unset).
    pub fn from_values(before: Option<&str>, after: Option<&str>, auto: Option<&str>) -> CaseConfig {
        let mut c = CaseConfig::default();
        let secs = |v: Option<&str>, lo: f64, hi: f64| {
            v.and_then(|v| v.trim().parse::<f64>().ok()).filter(|s| s.is_finite()).map(|s| (s.clamp(lo, hi) * 1e6) as u64)
        };
        if let Some(us) = secs(before, 1.0, 120.0) {
            c.before_us = us;
        }
        if let Some(us) = secs(after, 0.0, 60.0) {
            c.after_us = us;
        }
        if let Some(v) = auto {
            c.auto = !matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no");
        }
        c
    }
}

/// What opened a case.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trigger {
    /// F4 (or another mark): the Mark event's id (0 if the black box gave
    /// none) and its label.
    Mark { event: u64, label: String },
    /// An online verdict: its event's id, detector id, severity, first frame.
    Verdict { event: u64, detector: u16, severity: Severity, first_frame: u64 },
}

/// A case asked for and waiting for its after-window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    /// 1, 2 … in the session.
    pub n: u32,
    /// The moment (session microseconds).
    pub at_us: u64,
    /// The frame being made then.
    pub frame: u64,
    pub trigger: Trigger,
}

/// The queue of cases asked for: numbering, throttling of automatic ones,
/// which are due. No I/O (the global one is driven by `mud-bb`).
#[derive(Debug, Default)]
pub struct Cases {
    pub cfg: CaseConfig,
    next_n: u32,
    pending: Vec<Request>,
    last_auto_us: Option<u64>,
    /// Requests dropped ([`MAX_PENDING`] waiting) and automatic ones held
    /// back by the throttle.
    pub dropped: u64,
    pub throttled: u64,
}

impl Cases {
    pub fn new(cfg: CaseConfig) -> Cases {
        Cases { cfg, ..Cases::default() }
    }

    fn push(&mut self, at_us: u64, frame: u64, trigger: Trigger) -> Option<u32> {
        if self.pending.len() >= MAX_PENDING {
            self.dropped += 1;
            return None;
        }
        self.next_n += 1;
        let n = self.next_n;
        self.pending.push(Request { n, at_us, frame, trigger });
        Some(n)
    }

    /// F4: always queued (even while other cases wait); the case's number.
    pub fn mark(&mut self, at_us: u64, frame: u64, event: u64, label: &str) -> Option<u32> {
        self.push(at_us, frame, Trigger::Mark { event, label: label.to_owned() })
    }

    /// A recorded Verdict event: a case if automatic cases are on, its
    /// severity is Problem or worse and none was opened in the last
    /// `auto_gap_us`.
    pub fn verdict(&mut self, e: &EventRec) -> Option<u32> {
        if !self.cfg.auto || e.kind != EventKind::Verdict as u16 {
            return None;
        }
        let severity = Severity::from_code(e.p[1])?;
        if severity < Severity::Problem {
            return None;
        }
        if self.last_auto_us.is_some_and(|t| e.us.saturating_sub(t) < self.cfg.auto_gap_us) {
            self.throttled += 1;
            return None;
        }
        let trigger = Trigger::Verdict { event: e.id, detector: e.p[0] as u16, severity, first_frame: e.p[3] };
        let n = self.push(e.us, e.frame as u64, trigger)?;
        self.last_auto_us = Some(e.us);
        Some(n)
    }

    /// Takes out the requests whose after-window has passed at `now_us`.
    pub fn due(&mut self, now_us: u64) -> Vec<Request> {
        let after = self.cfg.after_us;
        let (due, wait) = std::mem::take(&mut self.pending).into_iter().partition(|r| r.at_us + after <= now_us);
        self.pending = wait;
        due
    }

    /// Takes out every request (the run's end: written with what there is).
    pub fn all(&mut self) -> Vec<Request> {
        std::mem::take(&mut self.pending)
    }

    pub fn waiting(&self) -> usize {
        self.pending.len()
    }
}

/// A case's records: frames and events of its window, with what they cite.
#[derive(Debug, Default)]
pub struct Window {
    pub from_us: u64,
    pub to_us: u64,
    pub frames: Vec<FrameRec>,
    pub events: Vec<EventRec>,
    /// The notes of `events` (by event id).
    pub notes: BTreeMap<u64, String>,
    /// The strings `events` cite (by id).
    pub strings: BTreeMap<u32, String>,
}

impl Window {
    pub fn note(&self, id: u64) -> Option<&str> {
        self.notes.get(&id).map(String::as_str)
    }
}

/// The window of `req` in `snap`: `before_us` before its moment (earlier if
/// a verdict's first frame is earlier, by at most `before_us` more) to
/// `after_us` after.
pub fn window(snap: &Snapshot, req: &Request, cfg: &CaseConfig) -> Window {
    let mut focus = req.at_us;
    if let Trigger::Verdict { first_frame, .. } = req.trigger
        && let Some(f) = snap.frames.iter().find(|f| f.frame() == first_frame)
    {
        focus = focus.min(f.time_us().max(req.at_us.saturating_sub(cfg.before_us)));
    }
    let from_us = focus.saturating_sub(cfg.before_us);
    let to_us = req.at_us + cfg.after_us + 1;
    let mut frames: Vec<FrameRec> = snap.frames_between(from_us, to_us).copied().collect();
    frames.sort_by_key(|f| (f.time_us(), f.frame()));
    let mut events: Vec<EventRec> = snap.events_between(from_us, to_us).copied().collect();
    events.sort_by_key(|e| (e.us, e.id));
    let ids: HashMap<u64, ()> = events.iter().filter(|e| e.has_note()).map(|e| (e.id, ())).collect();
    let notes = snap.notes.iter().filter(|(id, _)| ids.contains_key(id)).map(|(id, t)| (*id, t.to_string())).collect();
    let strings = events
        .iter()
        .filter(|e| e.text != StrId::NONE.0)
        .filter_map(|e| snap.string(StrId(e.text)).map(|s| (e.text, s.to_owned())))
        .collect();
    Window { from_us, to_us, frames, events, notes, strings }
}

/// Session microseconds as `hh:mm:ss`.
pub fn clock(us: u64) -> String {
    let s = us / 1_000_000;
    format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

/// The title inside an online verdict's note (`[problem] detector: title —
/// likely: …`).
pub fn verdict_title(note: &str) -> &str {
    let rest = note.split_once("] ").map_or(note, |x| x.1);
    let rest = rest.split_once(": ").map_or(rest, |x| x.1);
    rest.split(" — likely:").next().unwrap_or(rest).trim()
}

/// The verdicts of a window: the detectors run over it, then the online
/// ones recorded in it that they did not repeat. Worst first.
pub fn verdicts(w: &Window) -> Vec<Verdict> {
    let mut out = detect::run_frames(&w.frames, &w.events);
    for e in w.events.iter().filter(|e| e.kind == EventKind::Verdict as u16) {
        let id = e.p[0] as u16;
        if out.iter().any(|v| v.detector_id == id && v.frames.0 == e.p[3]) {
            continue;
        }
        let name = detect::DETECTORS.iter().find(|d| d.id == id).map_or("online", |d| d.name);
        let note = w.note(e.id).unwrap_or_default();
        out.push(Verdict {
            detector: name,
            detector_id: id,
            severity: Severity::from_code(e.p[1]).unwrap_or_default(),
            title: if note.is_empty() { format!("{name} (recorded while running)") } else { verdict_title(note).to_owned() },
            what: "Recorded by the online detector while the game ran.".into(),
            confidence: e.p[2].min(100) as f32 / 100.0,
            frames: (e.p[3], e.p[3]),
            us: (e.us, e.us),
            events: vec![e.id],
            key: format!("online-{id}-{}", e.p[3]),
            ..Verdict::default()
        });
    }
    out.sort_by(|a, b| b.severity.cmp(&a.severity).then(a.us.0.cmp(&b.us.0)));
    out
}

/// The case's title: what is wrong, in plain words.
pub fn title(req: &Request, w: &Window, verdicts: &[Verdict]) -> String {
    let top = verdicts.first().filter(|v| v.severity >= Severity::Warning);
    match &req.trigger {
        Trigger::Mark { label, .. } => {
            let at = format!("{label} at {}", clock(req.at_us));
            match mark_moment(req, w, verdicts) {
                Some(what) => format!("{at}: {what}"),
                None => at,
            }
        }
        Trigger::Verdict { event, .. } => {
            let own = w.note(*event).map(verdict_title).filter(|t| !t.is_empty());
            match (own, top) {
                (Some(t), _) => format!("{t} (at {})", clock(req.at_us)),
                (None, Some(v)) => format!("{} (at {})", v.title, clock(req.at_us)),
                (None, None) => format!("Automatic case at {}", clock(req.at_us)),
            }
        }
    }
}

/// What happened within [`MARK_NEAR_US`] of an F4 (2026-12-18; every F4
/// case of session-1797564062 was titled by the run-long "VRAM use went over
/// the 12 GB target"): image anomalies, hitches and texture trouble seen
/// then, else the strongest verdict that began in the window; run-long
/// states ([`detect::rank::steady`]) never.
pub fn mark_moment(req: &Request, w: &Window, verdicts: &[Verdict]) -> Option<String> {
    let near = |us: u64| us.abs_diff(req.at_us) <= MARK_NEAR_US;
    let mut parts = Vec::new();
    // Image anomalies (their own picture's time).
    let mut kinds: BTreeMap<&'static str, usize> = BTreeMap::new();
    for a in w.events.iter().filter_map(detect::image::Anomaly::from_event).filter(|a| near(a.us)) {
        *kinds.entry(a.kind.name()).or_default() += 1;
    }
    if !kinds.is_empty() {
        let mut k: Vec<_> = kinds.into_iter().collect();
        k.sort_by_key(|x| std::cmp::Reverse(x.1));
        let list: Vec<String> = k.iter().map(|(n, c)| format!("{n} ×{c}")).collect();
        parts.push(format!("image anomalies ({})", list.join(", ")));
    }
    // Hitches.
    let hitches: Vec<(FrameRec, u64, Cause, f32, String)> =
        top_hitches(w, 64).into_iter().filter(|h| near(h.0.time_us()) && h.0.get(Col::FrameUs) >= 50_000).collect();
    if let Some(worst) = hitches.first() {
        parts.push(format!(
            "{} hitch{} (worst {:.0} ms, {})",
            hitches.len(),
            if hitches.len() == 1 { "" } else { "es" },
            worst.0.get(Col::FrameUs) as f64 / 1e3,
            worst.2.label()
        ));
    }
    // Texture trouble: half-written uploads, late finds, textures gone gray.
    let (mut half, mut late, mut gray) = (0, 0, 0);
    for e in w.events.iter().filter(|e| near(e.us)) {
        match e.kind() {
            Some(EventKind::ReuploadSettled) if e.p[2] == 1 => half += 1,
            Some(EventKind::LateFind) => late += 1,
            Some(EventKind::StandInBegin) if e.aux & crate::payload::stand_in::HAD_TEXTURE != 0 => gray += 1,
            _ => {}
        }
    }
    let mut tex = Vec::new();
    if half > 0 {
        tex.push(format!("{half} half-written uploads"));
    }
    if late > 0 {
        tex.push(format!("{late} late finds"));
    }
    if gray > 0 {
        tex.push(format!("{gray} textures went to a stand-in"));
    }
    if !tex.is_empty() {
        parts.push(tex.join(", "));
    }
    if !parts.is_empty() {
        return Some(parts.join("; "));
    }
    verdicts
        .iter()
        .filter(|v| v.severity >= Severity::Warning && !detect::rank::steady(v) && v.us.0 >= w.from_us)
        .max_by(|a, b| a.severity.cmp(&b.severity).then(a.confidence.total_cmp(&b.confidence)))
        .map(|v| v.title.clone())
}

/// [`mark_moment`]'s reach around the mark.
pub const MARK_NEAR_US: u64 = 2_000_000;

fn median(mut v: Vec<u64>) -> u64 {
    if v.is_empty() {
        return 0;
    }
    v.sort_unstable();
    v[v.len() / 2]
}

/// The window's slowest frames above 1.5 times its median (at most `n`):
/// (frame record, median, cause, confidence, why).
pub fn top_hitches(w: &Window, n: usize) -> Vec<(FrameRec, u64, Cause, f32, String)> {
    // (The game's own frames: not loading / UI-only or generated; 2026-12-18.)
    let game = |f: &&FrameRec| f.get(Col::Flags) & (crate::flags::LOADING | crate::flags::GENERATED) == 0;
    let base = median(w.frames.iter().filter(game).map(|f| f.get(Col::FrameUs)).filter(|&u| u > 0).collect());
    let mut slow: Vec<&FrameRec> = w.frames.iter().filter(game).filter(|f| f.get(Col::FrameUs) * 2 > base * 3 && base > 0).collect();
    slow.sort_by_key(|f| std::cmp::Reverse(f.get(Col::FrameUs)));
    slow.into_iter()
        .take(n)
        .map(|f| {
            let (c, conf, why) = Cause::guess(f, base);
            (*f, base, c, conf, why)
        })
        .collect()
}

/// Texture events of the window by slot and address: (slot, address,
/// counts of late finds, marked finds, reuploads, settles that differ,
/// shown other, stand-ins begun), most first.
pub fn texture_rows(w: &Window) -> Vec<(u64, u64, [u64; 6])> {
    let mut by: BTreeMap<(u64, u64), [u64; 6]> = BTreeMap::new();
    for e in &w.events {
        let i = match e.kind() {
            Some(EventKind::LateFind) => 0,
            Some(EventKind::MarkedFind) => 1,
            Some(EventKind::Reupload) => 2,
            Some(EventKind::ReuploadSettled) if e.p[2] == 1 => 3,
            Some(EventKind::SlotShownOther) => 4,
            Some(EventKind::StandInBegin) => 5,
            _ => continue,
        };
        by.entry((e.p[0], e.p[1])).or_default()[i] += 1;
    }
    let mut v: Vec<_> = by.into_iter().map(|((s, a), c)| (s, a, c)).collect();
    // (Half-written uploads first, then the most events.)
    v.sort_by_key(|(_, _, c)| (std::cmp::Reverse(c[3]), std::cmp::Reverse(c.iter().sum::<u64>())));
    v
}

/// `case.md`'s text.
pub fn case_md(session: &str, req: &Request, cfg: &CaseConfig, w: &Window, verdicts: &[Verdict], cut_short: bool) -> String {
    let mut t = String::new();
    let _ = writeln!(t, "# {}\n", title(req, w, verdicts));
    let what = match &req.trigger {
        Trigger::Mark { label, event } => format!("{label} pressed (mark event {event})"),
        Trigger::Verdict { severity, detector, .. } => {
            let name = detect::DETECTORS.iter().find(|d| d.id == *detector).map_or("online", |d| d.name);
            format!("automatic: a {} verdict of {name} while running", severity.name())
        }
    };
    let _ = writeln!(t, "- Case {} of {session}: {what}, at {} into the run (frame {}).", req.n, clock(req.at_us), req.frame);
    let _ = writeln!(
        t,
        "- Window: {} to {} ({} s before, {} s after{}): {} frame records, {} events.",
        clock(w.from_us),
        clock(w.to_us),
        cfg.before_us / 1_000_000,
        cfg.after_us / 1_000_000,
        if cut_short { "; cut short: the run ended first" } else { "" },
        w.frames.len(),
        w.events.len()
    );
    let _ = writeln!(t, "- Files: `case.bb` (this window in the session format: `mudskipper report <case.bb>`).\n");

    let _ = writeln!(t, "## Verdicts\n");
    if verdicts.is_empty() {
        let _ = writeln!(t, "None found in the window.\n");
    }
    for v in verdicts {
        let _ = writeln!(t, "- **[{}] {}** ({}, frames {}-{})", v.severity.name(), v.title, v.detector, v.frames.0, v.frames.1);
        if !v.what.is_empty() {
            let _ = writeln!(t, "  - What: {}", v.what);
        }
        if !v.cause.is_empty() {
            let _ = writeln!(t, "  - Likely: {} ({:.0}%)", v.cause, v.confidence * 100.0);
        }
        for n in &v.next {
            let _ = writeln!(t, "  - Next: {n}");
        }
    }
    let _ = writeln!(t);

    let _ = writeln!(t, "## Top hitches\n");
    let hitches = top_hitches(w, 5);
    if hitches.is_empty() {
        let _ = writeln!(t, "None (no frame over 1.5 times the window's median).\n");
    } else {
        let _ = writeln!(t, "| frame | at | ms | usual ms | card ms | cause | why |\n|---|---|---|---|---|---|---|");
        for (f, base, c, conf, why) in &hitches {
            let _ = writeln!(
                t,
                "| {} | {} | {:.1} | {:.1} | {:.1} | {} ({:.0}%) | {} |",
                f.frame(),
                clock(f.time_us()),
                f.ms(Col::FrameUs),
                *base as f64 / 1000.0,
                f.ms(Col::CardUs),
                c.label(),
                conf * 100.0,
                why
            );
        }
        let _ = writeln!(t);
    }

    let _ = writeln!(t, "## Texture problems\n");
    let rows = texture_rows(w);
    if rows.is_empty() {
        let _ = writeln!(t, "None recorded in the window.\n");
    } else {
        let _ = writeln!(
            t,
            "| slot | address | late finds | marked finds | reuploads | settled, differs | shown other | stand-ins |\n|---|---|---|---|---|---|---|---|"
        );
        for (slot, at, c) in rows.iter().take(20) {
            let _ = writeln!(t, "| {slot} | {at:#x} | {} | {} | {} | {} | {} | {} |", c[0], c[1], c[2], c[3], c[4], c[5]);
        }
        if rows.len() > 20 {
            let _ = writeln!(t, "\n{} more in `case.bb`.", rows.len() - 20);
        }
        let _ = writeln!(t);
    }

    let _ = writeln!(t, "## Events by kind\n");
    let mut kinds: BTreeMap<&str, u64> = BTreeMap::new();
    for e in &w.events {
        *kinds.entry(e.kind().map_or("other", EventKind::name)).or_default() += 1;
    }
    if kinds.is_empty() {
        let _ = writeln!(t, "None.");
    }
    for (k, n) in kinds {
        let _ = writeln!(t, "- {k}: {n}");
    }
    t
}

/// The session file's header (its first bytes only).
pub fn read_header(path: &Path) -> io::Result<Header> {
    let mut f = std::fs::File::open(path)?;
    let mut head = [0u8; 16];
    f.read_exact(&mut head)?;
    let len = u32::from_le_bytes(head[12..16].try_into().unwrap()) as usize;
    let mut bytes = head.to_vec();
    bytes.resize(16 + len.min(16 << 20), 0);
    f.read_exact(&mut bytes[16..])?;
    Ok(Header::decode(&bytes)?.0)
}

/// Where a session's cases go: `<dir>/<session>.cases/`.
pub fn cases_dir(dir: &Path, session: &str) -> PathBuf {
    dir.join(format!("{session}.cases"))
}

/// A case written.
#[derive(Clone, Debug)]
pub struct Written {
    pub n: u32,
    /// The case's moment (session microseconds).
    pub at_us: u64,
    pub dir: PathBuf,
    pub title: String,
    pub from_us: u64,
    pub to_us: u64,
    pub frames: usize,
    pub events: usize,
    pub verdicts: usize,
}

/// Writes case `req` from `snap` into `root/case-<n>/` (`case.bb` with
/// `base`'s build, switches and PC; `case.md`). `cut_short`: the run ended
/// before the after-window.
pub fn write(root: &Path, base: &Header, req: &Request, cfg: &CaseConfig, snap: &Snapshot, cut_short: bool) -> io::Result<Written> {
    let w = window(snap, req, cfg);
    let dir = root.join(format!("case-{}", req.n));
    std::fs::create_dir_all(&dir)?;
    let mut h = Header::new(&base.build, &format!("{}-case-{}", base.session, req.n), 0, base.started_unix_ms);
    h.switches = base.switches.clone();
    h.pc = base.pc.clone();
    h.meta = base.meta.clone();
    h.meta.push(("case.n".into(), req.n.to_string()));
    h.meta.push(("case.of".into(), base.session.clone()));
    h.meta.push(("case.at_us".into(), req.at_us.to_string()));
    h.meta.push(("case.window_us".into(), format!("{}-{}", w.from_us, w.to_us)));
    let mut out = SessionWriter::create(&dir.join("case.bb"), &h)?;
    out.write_strings(w.strings.iter().map(|(id, s)| (*id, s.as_str())))?;
    out.write_frames(&w.frames)?;
    out.write_events(&w.events)?;
    out.write_notes(w.notes.iter().map(|(id, s)| (*id, s.as_str())))?;
    out.flush()?;
    drop(out);
    let v = verdicts(&w);
    let md = case_md(&base.session, req, cfg, &w, &v, cut_short);
    std::fs::write(dir.join("case.md"), &md)?;
    Ok(Written {
        n: req.n,
        at_us: req.at_us,
        title: md.lines().next().unwrap_or_default().trim_start_matches('#').trim().to_owned(),
        dir,
        from_us: w.from_us,
        to_us: w.to_us,
        frames: w.frames.len(),
        events: w.events.len(),
        verdicts: v.len(),
    })
}

// ---- the running session's cases ----

/// Called after each case is written (or failed): the engine adds its
/// pictures and logs it. Runs on `mud-bb` (or the thread of [`finish`]).
pub type Done = Box<dyn Fn(&io::Result<Written>) + Send + Sync>;

struct Global {
    cases: Cases,
    root: PathBuf,
    header: Header,
}

static GLOBAL: Mutex<Option<Global>> = Mutex::new(None);
static DONE: Mutex<Option<Done>> = Mutex::new(None);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Starts cases for the running black box (after [`crate::start`]): reads the
/// session file's header, registers the `mud-bb` hook. `done` runs after
/// each case. False if the black box is not running.
pub fn install(cfg: CaseConfig, done: Option<Done>) -> bool {
    let (Some(path), Some(session)) = (crate::session_path(), crate::session_name()) else { return false };
    let header = read_header(path).unwrap_or_else(|_| Header::new("unknown", session, 0, 0));
    let root = cases_dir(path.parent().unwrap_or(Path::new(".")), session);
    *lock(&DONE) = done;
    *lock(&GLOBAL) = Some(Global { cases: Cases::new(cfg), root, header });
    crate::on_tick(Box::new(tick));
    true
}

/// F4: a case around now (the mark event `event`, `label`). Never waits for
/// I/O: queued for `mud-bb`. The case's number, if queued.
pub fn request_mark(event: u64, label: &str) -> Option<u32> {
    let (now, frame) = (crate::now_us(), crate::current_frame() as u64);
    lock(&GLOBAL).as_mut()?.cases.mark(now, frame, event, label)
}

fn tick(t: &Tick<'_>) {
    let (due, root, header, cfg) = {
        let mut g = lock(&GLOBAL);
        let Some(g) = g.as_mut() else { return };
        for e in t.events {
            g.cases.verdict(e);
        }
        let due = g.cases.due(t.now_us);
        if due.is_empty() {
            return;
        }
        (due, g.root.clone(), g.header.clone(), g.cases.cfg.clone())
    };
    let snap = t.recorder.snapshot();
    write_all(&root, &header, &due, &cfg, &snap);
}

fn write_all(root: &Path, header: &Header, due: &[Request], cfg: &CaseConfig, snap: &Snapshot) {
    for r in due {
        let result = write(root, header, r, cfg, snap, snap.taken_us < r.at_us + cfg.after_us);
        if let Some(d) = lock(&DONE).as_ref() {
            d(&result);
        }
    }
}

/// The run's end (after [`crate::stop`]): the cases still waiting for their
/// after-window are written with what there is.
pub fn finish() {
    let (due, root, header, cfg) = {
        let mut g = lock(&GLOBAL);
        let Some(g) = g.as_mut() else { return };
        let due = g.cases.all();
        if due.is_empty() {
            return;
        }
        (due, g.root.clone(), g.header.clone(), g.cases.cfg.clone())
    };
    let Some(snap) = crate::snapshot() else { return };
    write_all(&root, &header, &due, &cfg, &snap);
}

/// Cases waiting for their after-window now.
pub fn waiting() -> usize {
    lock(&GLOBAL).as_ref().map_or(0, |g| g.cases.waiting())
}

#[cfg(test)]
mod tests;
