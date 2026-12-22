//! Texture detectors (2026-12-18): half-written uploads, stale textures and
//! stand-ins held too long, each grouped by slot and address. Payload layouts:
//! [`crate::payload`] and the schema's `fields()`.
//!
//! - [`half_written`]: a ReuploadSettled with `differs` = 1 within
//!   [`settle_frames`] frames: the upload read bytes still being written. Its
//!   Reupload (the latest of that slot and address before it) gives the size,
//!   format and who was writing at the look and at the upload (`aux`,
//!   [`payload::reupload`]); the settled event's `aux` who is writing now
//!   ([`payload::settled`]); its text or note any writer named in words. The
//!   fill-complete hold (`MUD_TEX_FILL_COMPLETE`) acted on a texture when a
//!   StandInBegin of [`payload::stand_in::HELD`] came for that slot and
//!   address before the settled event (and was ended by its cap when the
//!   settled `aux` has [`payload::settled::CAPPED`]).
//! - [`stale`]: LateFind, MarkedFind and SlotShownOther by slot and address,
//!   with the frames shown stale and the writers ([`payload::WRITER_NAMES`]).
//! - [`stand_ins`]: StandInBegin/End per slot held over [`STAND_IN_LONG_US`]
//!   (and those never ended).

use super::{Severity, Step, Verdict, View};
use crate::payload::{self, NONE16, WRITER_NAMES, unpack_u16x4};
use crate::schema::{Col, EventKind, EventRec, StrId, unpack_fmt_w_h};
use std::collections::{BTreeMap, BTreeSet};

/// A stand-in shown longer than this (µs) is reported.
pub const STAND_IN_LONG_US: u64 = 2_000_000;
/// Rows cited per verdict.
const WORST: usize = 10;

/// `MUD_REUPLOAD_TRACE_FRAMES` (8 when unset or not a number; 1 to 1,000),
/// as the trace reads it.
pub fn settle_frames(view: &View<'_>) -> u64 {
    view.switch("MUD_REUPLOAD_TRACE_FRAMES")
        .and_then(|v| v.trim().parse::<u64>().ok())
        .map_or(8, |n| n.clamp(1, 1_000))
}

/// Whether the fill-complete hold was on in the run (on unless `0`/`off`).
fn fill_complete_on(view: &View<'_>) -> bool {
    !matches!(view.switch("MUD_TEX_FILL_COMPLETE").as_deref().map(str::trim), Some("0" | "off" | "false" | "no"))
}

/// `MUD_REUPLOAD_TRACE` advice: where it was on, read its lines (no "turn it
/// on" for a switch that was on; 2026-12-18).
fn trace_advice(view: &View<'_>, off: &str, on: &str) -> String {
    let was_on = view.switch("MUD_REUPLOAD_TRACE").is_some_and(|v| !matches!(v.trim(), "" | "0" | "off" | "false" | "no"));
    if was_on { format!("MUD_REUPLOAD_TRACE was on in this run: {on}") } else { format!("MUD_REUPLOAD_TRACE=1 {off}") }
}

/// An event's writer in words: its text, else the `writer=` field of its
/// note (an imported log line), its numbers left out ("ds 38f ago, notice
/// 3f ago" → "ds, notice"); `None` for "none known".
fn named_writer(view: &View<'_>, e: &EventRec) -> Option<String> {
    let t = e.text_id();
    if t != StrId::NONE
        && let Some(s) = view.string(t).filter(|s| !s.is_empty())
    {
        return Some(s.to_string());
    }
    if e.has_note() {
        return view.note(e.id).and_then(writer_field);
    }
    None
}

/// The `writer=` field of a log line, as words.
pub fn writer_field(line: &str) -> Option<String> {
    let at = line.find("writer=")? + "writer=".len();
    let rest = &line[at..];
    let value = if let Some(q) = rest.strip_prefix('"') {
        &q[..q.find('"').unwrap_or(q.len())]
    } else {
        // Up to the next ` key=`.
        let mut end = rest.len();
        let mut from = 0;
        while let Some(eq) = rest[from..].find('=') {
            let eq = from + eq;
            if let Some(sp) = rest[..eq].rfind(' ') {
                end = sp;
                break;
            }
            from = eq + 1;
        }
        &rest[..end]
    };
    let words: Vec<String> = value
        .split(',')
        .map(|p| p.split_whitespace().filter(|w| !w.starts_with(|c: char| c.is_ascii_digit()) && *w != "ago").collect::<Vec<_>>().join(" "))
        .filter(|w| !w.is_empty())
        .collect();
    let joined = words.join(", ");
    (!joined.is_empty() && joined != "none known").then_some(joined)
}

/// The writer bits of a find's `aux` ([`WRITER_NAMES`]).
fn writer_bits(bits: u8) -> impl Iterator<Item = &'static str> {
    WRITER_NAMES.iter().enumerate().filter(move |(i, _)| bits >> i & 1 != 0).map(|(_, n)| *n)
}

fn shape(fmt_w_h: u64, bytes: u64) -> String {
    let size = if bytes > 0 { format!(", {} KB", bytes.div_ceil(1024)) } else { String::new() };
    if fmt_w_h == 0 {
        return if bytes > 0 { size[2..].to_string() } else { "shape unknown".into() };
    }
    let (fmt, w, h) = unpack_fmt_w_h(fmt_w_h);
    if w == 0 || h == 0 {
        // Not a packed shape (an older layout's bytes).
        return if bytes > 0 { size[2..].to_string() } else { "shape unknown".into() };
    }
    format!("{w}x{h} format {fmt}{size}")
}

/// What one slot and address gathered.
#[derive(Clone, Debug, Default)]
pub struct TextureRow {
    pub slot: u64,
    pub address: u64,
    /// Events counted (half-written uploads; finds).
    pub count: u64,
    /// Half-written: re-uploads settled in all; stale: the most frames it was
    /// surely shown stale (a late find's least; finds of one texture repeat
    /// the same staleness).
    pub frames: u64,
    /// Stale: the most frames it may have been shown stale (a late find's
    /// most: the look schedule cannot tell closer).
    pub most: u64,
    pub bytes: u64,
    pub fmt_w_h: u64,
    /// Writers named (codes and words), at most 8.
    pub writers: Vec<String>,
    /// Half-written: how many the fill-complete hold had acted on, and of
    /// those how many its cap ended.
    pub held: u64,
    pub capped: u64,
    /// Stale: by kind (late, marked, shown other).
    pub kinds: [u64; 3],
    /// Stale: late finds past the schedule (the texture keeps changing:
    /// looked at again and again and found changed again).
    pub unsteady: u64,
    pub first: (u64, u64),
    pub last: (u64, u64),
    pub events: Vec<u64>,
}

impl TextureRow {
    fn new(slot: u64, address: u64) -> TextureRow {
        TextureRow { slot, address, first: (u64::MAX, 0), ..TextureRow::default() }
    }

    fn see(&mut self, e: &EventRec) {
        if e.us < self.first.0 {
            self.first = (e.us, e.frame as u64);
        }
        if e.us >= self.last.0 {
            self.last = (e.us, e.frame as u64);
        }
        if self.events.len() < 16 {
            self.events.push(e.id);
        }
    }

    /// Adds writers ("ds, notice" is two).
    fn writer(&mut self, ws: &str) {
        for w in ws.split(", ").filter(|w| !w.is_empty()) {
            if !self.writers.iter().any(|x| x == w) && self.writers.len() < 8 {
                self.writers.push(w.to_string());
            }
        }
    }

    fn writers_text(&self) -> String {
        if self.writers.is_empty() { "writer not known".into() } else { format!("written by {}", self.writers.join(" / ")) }
    }
}

fn span(v: &mut Verdict, rows: &[&TextureRow]) {
    v.us = (rows.iter().map(|r| r.first.0).min().unwrap_or(0), rows.iter().map(|r| r.last.0).max().unwrap_or(0));
    v.frames = (
        rows.iter().min_by_key(|r| r.first.0).map_or(0, |r| r.first.1),
        rows.iter().max_by_key(|r| r.last.0).map_or(0, |r| r.last.1),
    );
}

fn writer_counts(rows: &[TextureRow]) -> Vec<(String, u64)> {
    let mut m: BTreeMap<&str, u64> = BTreeMap::new();
    for r in rows {
        for w in &r.writers {
            *m.entry(w.as_str()).or_default() += r.count;
        }
    }
    let mut ws: Vec<(String, u64)> = m.into_iter().map(|(w, n)| (w.to_string(), n)).collect();
    ws.sort_by_key(|x| std::cmp::Reverse(x.1));
    ws
}

/// Half-written uploads: the rows by slot and address (worst first) and the
/// re-uploads settled in all.
pub fn half_written_rows(view: &View<'_>) -> (Vec<TextureRow>, u64) {
    use payload::{reupload, settled, stand_in};
    let within = settle_frames(view);
    // The latest Reupload of each slot/address: bytes, shape, aux.
    let mut last_upload: BTreeMap<(u64, u64), (u64, u64, u16)> = BTreeMap::new();
    let mut held: BTreeSet<(u64, u64)> = BTreeSet::new();
    let mut rows: BTreeMap<(u64, u64), TextureRow> = BTreeMap::new();
    let mut settled_n = 0u64;
    for e in view.events {
        match e.kind() {
            Some(EventKind::Reupload) => {
                last_upload.insert((e.p[0], e.p[1]), (e.p[2], e.p[3], e.aux));
            }
            Some(EventKind::StandInBegin) if e.p[2] == stand_in::HELD => {
                held.insert((e.p[0], e.p[1]));
            }
            Some(EventKind::ReuploadSettled) => {
                settled_n += 1;
                let key = (e.p[0], e.p[1]);
                let r = rows.entry(key).or_insert_with(|| TextureRow::new(key.0, key.1));
                r.frames += 1;
                if e.p[2] != 1 || e.p[3] > within {
                    continue;
                }
                r.count += 1;
                if held.contains(&key) {
                    r.held += 1;
                }
                if e.aux & settled::CAPPED != 0 {
                    r.capped += 1;
                }
                if let Some((b, s, aux)) = last_upload.get(&key) {
                    r.bytes = *b;
                    r.fmt_w_h = *s;
                    if aux & (reupload::DS_AT_FIND | reupload::DS_AT_UPLOAD) != 0 {
                        r.writer("DirectStorage read on its way at the upload");
                    }
                    if aux & (reupload::COMING_AT_FIND | reupload::COMING_AT_UPLOAD) != 0 {
                        r.writer("the runtime writing through its own view at the upload");
                    }
                }
                if e.aux & settled::DS_NOW != 0 {
                    r.writer("DirectStorage read still landing");
                }
                if e.aux & settled::COMING_NOW != 0 {
                    r.writer("the runtime still writing through its own view");
                }
                if let Some(w) = named_writer(view, e) {
                    r.writer(&w);
                }
                r.see(e);
            }
            _ => {}
        }
    }
    let mut out: Vec<TextureRow> = rows.into_values().filter(|r| r.count > 0).collect();
    out.sort_by(|a, b| b.count.cmp(&a.count).then(b.bytes.cmp(&a.bytes)));
    (out, settled_n)
}

/// The detector: uploads that read bytes still being written.
pub fn half_written(view: &View<'_>) -> Vec<Verdict> {
    let (all, settled) = half_written_rows(view);
    let (dynamic, rows): (Vec<TextureRow>, Vec<TextureRow>) = all.into_iter().partition(is_dynamic);
    let mut out = Vec::new();
    if !dynamic.is_empty() {
        out.push(rewritten_constantly(&dynamic));
    }
    if rows.is_empty() {
        return out;
    }
    let total: u64 = rows.iter().map(|r| r.count).sum();
    let held: u64 = rows.iter().map(|r| r.held).sum();
    let capped: u64 = rows.iter().map(|r| r.capped).sum();
    let switch_on = fill_complete_on(view);
    // Whether the hold acted is only known where its stand-ins were
    // recorded (the game's black box); an imported log has none, and that
    // is "unknown", not "never" (2026-12-18).
    let hold_seen = view.events_of(EventKind::StandInBegin).any(|e| e.p[2] == payload::stand_in::HELD);
    let mut v = Verdict::new(
        Severity::Problem,
        format!(
            "{total} upload{} of {} texture{} copied the texture while the title was still writing it",
            if total == 1 { "" } else { "s" },
            rows.len(),
            if rows.len() == 1 { "" } else { "s" }
        ),
    );
    let hold = if !switch_on {
        " MUD_TEX_FILL_COMPLETE was off.".to_string()
    } else if hold_seen {
        format!(" The fill-complete hold had acted on {held} of them ({capped} ended by its cap).")
    } else {
        " Whether the fill-complete hold acted on them is unknown (not recorded in this log).".to_string()
    };
    v.what = format!(
        "{total} of {settled} re-uploads, looked at again within {} frames, had changed since: the copy on the card can show part old, part new bytes until the next upload. In {} slot/address pairs; textures the title rewrites all the time are counted apart.{hold}",
        settle_frames(view),
        rows.len(),
    );
    let ws = writer_counts(&rows);
    v.cause = if ws.is_empty() {
        "the texture's memory was still being filled when it was uploaded (the writer was not recorded)".into()
    } else {
        format!(
            "the texture's memory was still being filled when it was uploaded; writers: {}",
            ws.iter().take(4).map(|(w, n)| format!("{w} ({n})")).collect::<Vec<_>>().join(", ")
        )
    };
    v.confidence = if ws.is_empty() { 0.7 } else { 0.85 };
    let refs: Vec<&TextureRow> = rows.iter().collect();
    span(&mut v, &refs);
    for r in rows.iter().take(WORST) {
        v.events.extend(&r.events);
        v.steps.push(Step {
            us: r.first.0,
            frame: r.first.1,
            text: format!(
                "slot {} @{:#x} {}: {} of {} settled differed{}; {}",
                r.slot,
                r.address,
                shape(r.fmt_w_h, r.bytes),
                r.count,
                r.frames,
                if hold_seen { format!(", hold acted on {} ({} capped)", r.held, r.capped) } else { String::new() },
                r.writers_text()
            ),
        });
    }
    v.steps.sort_by_key(|s| s.us);
    if ws.is_empty() {
        v.missing.push("who wrote these textures (Reupload / ReuploadSettled aux bits, text or note)".into());
    }
    if rows.iter().all(|r| r.fmt_w_h == 0 && r.bytes == 0) {
        v.missing.push("Reupload events (size and format of these textures)".into());
    }
    if !switch_on {
        v.next.push("MUD_TEX_FILL_COMPLETE was off: turn it on (unset it) so textures are held until their bytes settle".into());
    } else if !hold_seen {
        v.missing.push("the fill-complete hold's stand-ins (StandInBegin of HELD): whether the hold acted is unknown (not recorded in this log)".into());
    } else if held < total {
        v.next.push(format!(
            "The fill-complete hold did not act on {} of {total}: these writers are not waited for (see the writers above)",
            total - held
        ));
    }
    if capped > 0 {
        v.next.push(format!("{capped} holds were ended by their cap: the bytes took longer than the cap to settle"));
    }
    v.next.push(trace_advice(
        view,
        "logs REUPLOAD TRACE/SETTLED lines with the hashes for these slots",
        "its REUPLOAD TRACE/SETTLED lines in the log have the hashes and the writers of these slots",
    ));
    v.key = "texture:half_written".into();
    out.insert(0, v);
    out
}

/// A texture changed again after nearly every re-upload, many times: one
/// the title rewrites all the time (a video, a dynamic texture), not a
/// half-written upload.
pub fn is_dynamic(r: &TextureRow) -> bool {
    r.count >= DYNAMIC_MIN && r.count * 10 >= r.frames * 9
}

/// [`is_dynamic`]: this many differing settles at least.
pub const DYNAMIC_MIN: u64 = 100;

fn rewritten_constantly(rows: &[TextureRow]) -> Verdict {
    let total: u64 = rows.iter().map(|r| r.count).sum();
    let mut v = Verdict::new(
        Severity::Info,
        format!(
            "{} texture{} rewritten all the time ({total} re-uploads that changed again)",
            rows.len(),
            if rows.len() == 1 { " is" } else { "s are" }
        ),
    );
    v.what = format!(
        "{} slot/address pairs changed again after 90% or more of their re-uploads, {DYNAMIC_MIN} times or more each: textures the title rewrites every few frames (videos, screens, dynamic maps).",
        rows.len()
    );
    v.cause = "the title keeps writing these textures; each upload is a snapshot of a moving picture".into();
    v.confidence = 0.6;
    let refs: Vec<&TextureRow> = rows.iter().collect();
    span(&mut v, &refs);
    for r in rows.iter().take(WORST) {
        v.events.extend(&r.events);
        v.steps.push(Step {
            us: r.first.0,
            frame: r.first.1,
            text: format!(
                "slot {} @{:#x} {}: {} of {} settled differed; {}",
                r.slot,
                r.address,
                shape(r.fmt_w_h, r.bytes),
                r.count,
                r.frames,
                r.writers_text()
            ),
        });
    }
    v.steps.sort_by_key(|s| s.us);
    v.next.push("Harmless unless these show torn or flickering on screen; then they need an upload every frame they change, without a settle wait".into());
    v.key = "texture:rewritten_constantly".into();
    v
}

/// The [`payload::kin`] code in words.
fn kin_name(k: u64) -> &'static str {
    match k {
        payload::kin::MOVED => "the same texture placed elsewhere",
        payload::kin::SIZED => "the same shape in another size",
        payload::kin::OTHER => "another texture",
        payload::kin::NONE => "a view its shaders cannot read",
        _ => "something else",
    }
}

/// The frames after an upload from which a look's find is late (the GPU
/// crate's `late_find::LATE_FRAMES`: 4 + 12 + 40).
const LATE_FRAMES: u64 = 56;

/// Whether LateFind `e` is the look that released a fill hold news of the
/// memory began, as builds before lane tex-d5 (2026-12-19) recorded it: the
/// schedule's first step (which comes 1 or 4 frames after an upload) 56 or
/// more frames after the upload. Session 1797643274 had 3,809 such lines
/// of its 4,887, the drive before none: the change was found as it came
/// and the slot showed its last whole upload for the hold's few frames (by
/// design), not old bytes for the frames since that upload. Later builds
/// record no late find for them (the `lane_tex_hold_*` columns count them).
/// Pure.
pub fn is_hold_release(e: &EventRec) -> bool {
    e.kind() == Some(EventKind::LateFind)
        && payload::unpack_late_aux(e.aux).1 == 0
        && unpack_u16x4(e.p[2])[0] >= LATE_FRAMES
}

/// Stale textures: the rows by slot and address, worst first.
pub fn stale_rows(view: &View<'_>) -> Vec<TextureRow> {
    let mut rows: BTreeMap<(u64, u64), TextureRow> = BTreeMap::new();
    for e in view.events {
        // (Stale least and most frames; a marked find's staleness is not
        // known — the cleaner's mark caught the change and uploaded again.)
        let (k, least, most) = match e.kind() {
            Some(EventKind::LateFind) if is_hold_release(e) => continue,
            Some(EventKind::LateFind) => {
                // (frames after the upload, stale least, stale most, since the writer)
                let l = unpack_u16x4(e.p[2]);
                let most = if l[2] != 0 && l[2] != NONE16 { l[2] } else { l[0] };
                (0, if l[1] != NONE16 { l[1].min(most) } else { 0 }, most)
            }
            Some(EventKind::MarkedFind) => (1, 0, 0),
            Some(EventKind::SlotShownOther) => (2, 1, 1),
            _ => continue,
        };
        let key = (e.p[0], e.p[1]);
        let r = rows.entry(key).or_insert_with(|| TextureRow::new(key.0, key.1));
        r.count += 1;
        r.kinds[k] += 1;
        // (`kept` = kept in the unsteady ring, true for most finds: only the
        // look past the schedule says the texture keeps changing.)
        let unsteady = k == 0 && payload::unpack_late_aux(e.aux).1 == payload::CHECK_UNSTEADY;
        if unsteady {
            r.unsteady += 1;
        } else {
            r.frames = r.frames.max(least);
            r.most = r.most.max(most);
        }
        if k == 2 {
            r.writer(&format!("shown {} @{:#x}", kin_name(e.p[3]), e.p[2]));
        } else {
            if e.p[3] != 0 {
                r.fmt_w_h = e.p[3];
            }
            for w in writer_bits(e.aux as u8) {
                r.writer(w);
            }
        }
        if let Some(w) = named_writer(view, e) {
            r.writer(&w);
        }
        r.see(e);
    }
    let mut out: Vec<TextureRow> = rows.into_values().collect();
    out.sort_by(|a, b| b.frames.cmp(&a.frames).then(b.count.cmp(&a.count)));
    out
}

/// A texture keeps changing: found changed again (past the schedule or by
/// a mark) this many times at least …
const KEEPS_CHANGING_MIN: u64 = 50;
/// … and this many times its late finds of the schedule.
const KEEPS_CHANGING_TIMES: u64 = 5;

/// The detector: textures shown stale or another texture shown in a slot.
pub fn stale(view: &View<'_>) -> Vec<Verdict> {
    let all = stale_rows(view);
    // (2026-12-18: a slot showing another texture is by design — it keeps
    // its previous texture (or the same placed one, moved or sized) while
    // the new one waits: about 116k of 117k events of the drives of
    // 2026-12-18. Not old bytes the title changed; counted aside only.)
    let shown_other: u64 = all.iter().map(|r| r.kinds[2]).sum();
    let shown_other_pairs = all.iter().filter(|r| r.kinds[2] > 0).count();
    let all: Vec<TextureRow> = all.into_iter().filter(|r| r.count > r.kinds[2]).collect();
    if all.is_empty() {
        return Vec::new();
    }
    // Told apart (2026-12-18, from the drives of 2026-12-18): a late find of
    // the look schedule or a slot showing another texture is a texture shown
    // wrong; a find past the schedule (a texture that keeps changing), a
    // marked find (the texture cleaner caught the change and uploaded
    // again) and the textures the half-written detector finds rewritten all
    // the time are the system keeping up, not counted in the headline.
    let dynamic: BTreeSet<(u64, u64)> =
        half_written_rows(view).0.iter().filter(|r| is_dynamic(r)).map(|r| (r.slot, r.address)).collect();
    // A texture found changed again at nearly every look (past the schedule
    // or by the cleaner's marks), with a few late finds among them, is one
    // the title rewrites all the time (the per-frame 128x72 slots of the
    // drives of 2026-12-18): its late finds are the looks catching a moving
    // picture, not a texture left wrong.
    let keeps_changing = |r: &TextureRow| {
        let again = r.unsteady + r.kinds[1];
        again >= KEEPS_CHANGING_MIN && again >= KEEPS_CHANGING_TIMES * (r.kinds[0] - r.unsteady)
    };
    let shown_wrong = |r: &TextureRow| r.kinds[0] > r.unsteady && !keeps_changing(r);
    let (rows, other): (Vec<TextureRow>, Vec<TextureRow>) =
        all.into_iter().partition(|r| shown_wrong(r) && !dynamic.contains(&(r.slot, r.address)));
    let changing = other.iter().filter(|r| r.unsteady > 0 || keeps_changing(r)).count();
    let marked_only = other.iter().filter(|r| r.unsteady == 0 && !keeps_changing(r) && r.kinds[1] > 0).count();
    let marked_n: u64 = other.iter().chain(&rows).map(|r| r.kinds[1]).sum();
    let dynamic_n = other.iter().filter(|r| dynamic.contains(&(r.slot, r.address))).count();
    let aside = {
        let mut parts = Vec::new();
        if changing > 0 {
            parts.push(format!("{changing} that keep changing (found changed again at nearly every look: the title rewrites them)"));
        }
        if marked_only > 0 {
            parts.push(format!("{marked_only} caught changed by the texture cleaner's marks and uploaded again ({marked_n} marked finds; how long they showed old bytes is not recorded)"));
        }
        if dynamic_n > 0 {
            parts.push(format!("{dynamic_n} the half-written verdict lists as rewritten all the time"));
        }
        if shown_other > 0 {
            parts.push(format!(
                "{shown_other} slot_shown_other events on {shown_other_pairs} slot/address pairs (by design: a slot keeps its previous texture while the new one waits)"
            ));
        }
        // (Lane tex-d5: the fill hold's releases, by design.)
        let released = view.events.iter().filter(|e| is_hold_release(e)).count();
        let (news, frames) = {
            let sum = |c: Col| view.frames.iter().map(|f| f.get(c)).sum::<u64>();
            (sum(Col::TexHoldNewsReleased), sum(Col::TexHoldFrames))
        };
        if released > 0 || news > 0 {
            parts.push(format!(
                "{} releases of the fill hold (the change found as it came, the slot showing its last whole upload while the texture filled{}: by design, not old bytes found late)",
                released as u64 + news,
                if frames > 0 { format!("; {frames} frames held in all") } else { String::new() }
            ));
        }
        parts
    };
    let mut out = Vec::new();
    if !rows.is_empty() {
        let late: u64 = rows.iter().map(|r| r.kinds[0] - r.unsteady).sum();
        let worst = rows.iter().max_by_key(|r| (r.frames, r.most)).map_or((0, 0), |r| (r.frames, r.most));
        let sev = if worst.0 >= 60 || rows.len() >= 10 { Severity::Problem } else { Severity::Warning };
        // (Units, 2026-12-18: rows are slot/address pairs and the count
        // finds; textures are told by their memory's address. Real cases
        // only: late finds of the look schedule, not the slots kept by
        // design.)
        let textures = rows.iter().map(|r| r.address).filter(|a| *a != 0).collect::<BTreeSet<_>>().len().max(1);
        let slots = rows.iter().map(|r| r.slot).collect::<BTreeSet<_>>().len();
        let finds = late;
        // (Lane rw-coldon, 2026-12-20: led by the distinct textures and
        // slots. Every look at one stuck slot is a find, so one slot read
        // "116 finds" and A/B comparisons of the finds misread.)
        let mut v = Verdict::new(
            sev,
            format!(
                "Old bytes shown after the title changed textures: {textures} texture{} in {slots} slot{} ({finds} find{} over {} slot/address pair{}; each repeated look at a stuck slot is a find)",
                if textures == 1 { "" } else { "s" },
                if slots == 1 { "" } else { "s" },
                if finds == 1 { "" } else { "s" },
                rows.len(),
                if rows.len() == 1 { "" } else { "s" }
            ),
        );
        v.what = format!(
            "{late} late find{} over {} slot/address pairs; the worst showed old bytes for {} to {} frames, by the look schedule's count (it cannot tell closer).{}",
            if late == 1 { "" } else { "s" },
            rows.len(),
            worst.0,
            worst.1.max(worst.0),
            if aside.is_empty() { String::new() } else { format!(" Not counted here: {}.", aside.join("; ")) }
        );
        let ws = writer_counts(&rows);
        v.cause = if let Some((c, w)) = ws
            .iter()
            .filter(|(w, _)| !w.starts_with("shown "))
            // (By textures, not finds: one texture's finds repeat.)
            .map(|(w, _)| (rows.iter().filter(|r| r.writers.iter().any(|x| x == w)).count(), w))
            .min_by_key(|x| std::cmp::Reverse(x.0))
        {
            format!(
                "the title wrote these textures again after we uploaded them and we found the change late; most often written by {w} ({c} of {} textures)",
                rows.len()
            )
        } else {
            "the title wrote these textures again after we uploaded them and we found the change late (the writer was not recorded)".into()
        };
        v.confidence = if ws.is_empty() { 0.6 } else { 0.75 };
        stale_steps(&mut v, &rows);
        if ws.is_empty() {
            v.missing.push("the writer of each texture (find events' aux writer bits)".into());
        }
        v.next.push(trace_advice(
            view,
            "to see what wrote these textures and when",
            "its lines in the log show what wrote these textures and when",
        ));
        v.next.push("Check the half_written_upload verdict: the same slots there mean the upload came too early".into());
        v.key = "texture:stale".into();
        out.push(v);
    }
    let keeping_up: Vec<TextureRow> = other.into_iter().filter(|r| !dynamic.contains(&(r.slot, r.address))).collect();
    if !keeping_up.is_empty() && (changing > 0 || marked_only > 0) {
        let mut v = Verdict::new(
            Severity::Info,
            format!(
                "{} texture{} changed after upload and {} uploaded again by the looks",
                keeping_up.len(),
                if keeping_up.len() == 1 { "" } else { "s" },
                if keeping_up.len() == 1 { "was" } else { "were" }
            ),
        );
        v.what = format!("Of them {}.", aside.iter().filter(|a| !a.contains("half-written")).cloned().collect::<Vec<_>>().join("; "));
        v.cause = "the title writes these textures after their upload; the looks find the change and upload them again".into();
        v.confidence = 0.6;
        stale_steps(&mut v, &keeping_up);
        v.next.push("Harmless unless these show old or flickering on screen; then check them with the half_written_upload and stale_texture verdicts".into());
        v.key = "texture:changed_again".into();
        out.push(v);
    }
    out
}

/// The stale verdicts' rows as steps (the worst [`WORST`]).
fn stale_steps(v: &mut Verdict, rows: &[TextureRow]) {
    let refs: Vec<&TextureRow> = rows.iter().collect();
    span(v, &refs);
    for r in rows.iter().take(WORST) {
        v.events.extend(&r.events);
        let late = r.kinds[0] - r.unsteady;
        let mut parts = Vec::new();
        if late > 0 {
            parts.push(format!("{late} late (old bytes shown {}..{} frames)", r.frames, r.most.max(r.frames)));
        }
        if r.unsteady > 0 {
            parts.push(format!("{} found changed again past the schedule", r.unsteady));
        }
        if r.kinds[1] > 0 {
            parts.push(format!("{} marked", r.kinds[1]));
        }
        if r.kinds[2] > 0 {
            parts.push(format!("{} shown other", r.kinds[2]));
        }
        v.steps.push(Step {
            us: r.first.0,
            frame: r.first.1,
            text: format!(
                "slot {} @{:#x}{}: {}; {}",
                r.slot,
                r.address,
                if r.fmt_w_h != 0 { format!(" ({})", shape(r.fmt_w_h, 0)) } else { String::new() },
                parts.join(", "),
                r.writers_text()
            ),
        });
    }
    v.steps.sort_by_key(|s| s.us);
}

/// One stand-in shown.
#[derive(Clone, Debug, PartialEq)]
pub struct StandIn {
    pub slot: u64,
    pub address: u64,
    /// [`payload::stand_in`] GRAY, NULL or HELD.
    pub stand_in: u64,
    pub reason: u64,
    pub begin: (u64, u64),
    /// µs held; to the view's end if it never ended.
    pub held_us: u64,
    pub held_frames: u64,
    pub ended: bool,
    pub events: Vec<u64>,
    /// How a fill-complete hold ended (`payload::stand_in::END_HOW`; 0: by a
    /// look, or not a hold). Lane cars-2b.
    pub end_how: u16,
    /// What a gray one waited for, last seen by the census
    /// (`payload::stand_in::wait_name`; 0: not seen). Lane cars-2b.
    pub wait: u64,
}

impl StandIn {
    /// What it was and why, in words.
    pub fn what(&self) -> String {
        use payload::stand_in::{FILL_BASE, GRAY, HELD, NULL, REASONS};
        match self.stand_in {
            HELD => format!("held on its last upload while filling (look path {})", self.reason.saturating_sub(FILL_BASE)),
            GRAY | NULL => format!(
                "{} ({})",
                if self.stand_in == GRAY { "gray" } else { "null view" },
                REASONS.get((self.reason as usize).wrapping_sub(1)).copied().unwrap_or("reason not known")
            ),
            k => format!("stand-in {k} (reason {})", self.reason),
        }
    }
}

/// Every stand-in in the view, begin to end per slot.
pub fn stand_in_spans(view: &View<'_>) -> Vec<StandIn> {
    let end_us = view.frames.last().map_or(0, |f| f.time_us()).max(view.events.last().map_or(0, |e| e.us));
    let end_frame = view.frames.last().map_or(0, |f| f.frame());
    let mut open: BTreeMap<u64, StandIn> = BTreeMap::new();
    let mut out = Vec::new();
    for e in view.events {
        match e.kind() {
            Some(EventKind::StandInBegin) => {
                if let Some(prev) = open.remove(&e.p[0]) {
                    // Begun again without an end: the earlier one ran to here.
                    let held_frames = (e.frame as u64).saturating_sub(prev.begin.1);
                    out.push(StandIn { held_us: e.us.saturating_sub(prev.begin.0), held_frames, ..prev });
                }
                // (Recorded late, `crate::slots`: p1 is how long before
                // this event it began, not an address; p3 carries the
                // view's format above the reason. 2026-12-18.)
                let late = e.aux & payload::stand_in::LATE != 0;
                let began = if late { e.us.saturating_sub(e.p[1]) } else { e.us };
                open.insert(
                    e.p[0],
                    StandIn {
                        slot: e.p[0],
                        address: if late { 0 } else { e.p[1] },
                        stand_in: e.p[2],
                        reason: payload::stand_in::unpack_reason(e.p[3]).0,
                        begin: (began, e.frame as u64),
                        held_us: 0,
                        held_frames: 0,
                        ended: false,
                        events: vec![e.id],
                        end_how: 0,
                        wait: 0,
                    },
                );
            }
            Some(EventKind::StandInEnd) => {
                let mut s = open.remove(&e.p[0]).unwrap_or(StandIn {
                    slot: e.p[0],
                    address: e.p[1],
                    stand_in: 0,
                    reason: 0,
                    begin: (e.us.saturating_sub(e.p[3]), (e.frame as u64).saturating_sub(e.p[2])),
                    held_us: 0,
                    held_frames: 0,
                    ended: true,
                    events: Vec::new(),
                    end_how: 0,
                    wait: 0,
                });
                s.ended = true;
                s.held_us = if e.p[3] > 0 { e.p[3] } else { e.us.saturating_sub(s.begin.0) };
                s.held_frames = if e.p[2] > 0 { e.p[2] } else { (e.frame as u64).saturating_sub(s.begin.1) };
                s.events.push(e.id);
                // (Lane cars-2b: how a hold ended.)
                if u64::from(e.aux & 0xF) == payload::stand_in::HELD {
                    s.end_how = payload::stand_in::end_how(e.aux);
                }
                out.push(s);
            }
            // (Lane cars-2b: what a long gray one waits for, the census's.)
            _ if e.kind == payload::stand_in::GRAY_WAIT_CODE => {
                if let Some(s) = open.get_mut(&e.p[0]) {
                    s.wait = e.p[1];
                    s.events.push(e.id);
                }
            }
            _ => {}
        }
    }
    for (_, mut s) in open {
        s.held_us = end_us.saturating_sub(s.begin.0);
        s.held_frames = end_frame.saturating_sub(s.begin.1);
        out.push(s);
    }
    out.sort_by_key(|s| s.begin.0);
    out
}

/// The detector: stand-ins shown longer than [`STAND_IN_LONG_US`].
pub fn stand_ins(view: &View<'_>) -> Vec<Verdict> {
    let all = stand_in_spans(view);
    let mut long: Vec<&StandIn> = all.iter().filter(|s| s.held_us > STAND_IN_LONG_US).collect();
    if long.is_empty() {
        return Vec::new();
    }
    long.sort_by_key(|s| std::cmp::Reverse(s.held_us));
    let never = long.iter().filter(|s| !s.ended).count();
    let worst = long[0].held_us;
    let sev = if worst >= 10_000_000 || long.len() >= 5 { Severity::Problem } else { Severity::Warning };
    let mut v = Verdict::new(
        sev,
        format!(
            "{} stand-in{} shown over {} s (longest {:.1} s)",
            long.len(),
            if long.len() == 1 { "" } else { "s" },
            STAND_IN_LONG_US / 1_000_000,
            worst as f64 / 1e6
        ),
    );
    // (Lane cars-2b: by kind, each with its causes.)
    let kinds = super::cars_hold::split(&long);
    // (Since 2026-12-18 most short stand-ins are only counted: the
    // SlotTally events hold how many began.)
    let tally = crate::slots::tally_of(view.events);
    v.what = format!(
        "{} of {} stand-ins were held over {} s{}; by kind: {}.",
        long.len(),
        (all.len() as u64).max(tally.begins),
        STAND_IN_LONG_US / 1_000_000,
        if never > 0 { format!(", {never} never ended") } else { String::new() },
        kinds
    );
    v.cause = super::cars_hold::cause(&long);
    v.confidence = 0.6;
    v.us = (long.iter().map(|s| s.begin.0).min().unwrap_or(0), long.iter().map(|s| s.begin.0 + s.held_us).max().unwrap_or(0));
    v.frames = (long.iter().map(|s| s.begin.1).min().unwrap_or(0), long.iter().map(|s| s.begin.1 + s.held_frames).max().unwrap_or(0));
    for s in long.iter().take(WORST) {
        v.events.extend(&s.events);
        v.steps.push(Step {
            us: s.begin.0,
            frame: s.begin.1,
            text: format!(
                "slot {} @{:#x}: {} ({}) held {:.1} s, {} frames{}",
                s.slot,
                s.address,
                s.what(),
                super::cars_hold::cause_of(s),
                s.held_us as f64 / 1e6,
                s.held_frames,
                if s.ended { "" } else { ", never ended" }
            ),
        });
    }
    v.steps.sort_by_key(|s| s.us);
    v.next.push("Check the stale_texture and half_written_upload verdicts and DirectStorage (ds_queued) for these slots".into());
    v.next.push("MUD_STANDIN_MAGENTA makes stand-ins visible on screen to find them while driving".into());
    v.key = "texture:stand_in_long".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;
    use crate::payload::{late_aux, marked_aux, pack_u16x4, reupload, settled, stand_in};
    use crate::schema::{FrameRec, pack_fmt_w_h};

    fn view<'a>(f: &'a [FrameRec], e: &'a [EventRec]) -> View<'a> {
        View { frames: f, events: e, history: &[], source: Source::None, online: false }
    }

    fn ev(id: u64, us: u64, frame: u32, kind: EventKind, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id, us, frame, kind: kind as u16, aux, p, ..EventRec::default() }
    }

    #[test]
    fn half_written_uploads_are_grouped_by_slot() {
        let shape = pack_fmt_w_h(71, 1024, 512);
        let mut e = Vec::new();
        let mut id = 0;
        let mut next = || {
            id += 1;
            id
        };
        for k in 0..5u64 {
            let t = k * 100_000;
            e.push(ev(next(), 1_000 + t, 10 + k as u32, EventKind::Reupload, reupload::DS_AT_UPLOAD, [7, 0xA000, 512 << 10, shape]));
            e.push(ev(next(), 2_000 + t, 18 + k as u32, EventKind::ReuploadSettled, 0, [7, 0xA000, 1, 8]));
        }
        // Another slot: held by the fill-complete hold, ended by its cap.
        e.push(ev(next(), 890_000, 69, EventKind::StandInBegin, 0, [9, 0xB000, stand_in::HELD, stand_in::FILL_BASE]));
        e.push(ev(next(), 900_000, 70, EventKind::ReuploadSettled, settled::CAPPED | settled::COMING_NOW, [9, 0xB000, 1, 3]));
        // Settled the same: not counted; differs past the window: not counted.
        e.push(ev(next(), 950_000, 72, EventKind::ReuploadSettled, 0, [11, 0xC000, 0, 8]));
        e.push(ev(next(), 960_000, 73, EventKind::ReuploadSettled, 0, [12, 0xD000, 1, 40]));
        let (rows, settled) = half_written_rows(&view(&[], &e));
        assert_eq!(settled, 8);
        assert_eq!(rows.len(), 2);
        assert_eq!((rows[0].slot, rows[0].count, rows[0].held), (7, 5, 0));
        assert_eq!((rows[1].slot, rows[1].held, rows[1].capped), (9, 1, 1));
        assert!(rows[0].writers[0].contains("DirectStorage"));
        assert!(rows[1].writers[0].contains("runtime"));
        assert_eq!(unpack_fmt_w_h(rows[0].fmt_w_h), (71, 1024, 512));
        let v = half_written(&view(&[], &e));
        assert_eq!(v.len(), 1);
        assert!(v[0].title.starts_with("6 uploads of 2 textures"), "{}", v[0].title);
        assert!(v[0].steps.iter().any(|s| s.text.contains("1024x512 format 71, 512 KB")), "{:?}", v[0].steps);
        assert!(v[0].next.iter().any(|n| n.contains("did not act on 5 of 6")), "{:?}", v[0].next);
        assert!(v[0].cause.contains("DirectStorage read on its way at the upload (5)"), "{}", v[0].cause);
        assert!(half_written(&view(&[], &e[13..])).is_empty());
    }

    #[test]
    fn stale_textures_by_slot() {
        let shape = pack_fmt_w_h(98, 256, 256);
        let e = vec![
            ev(1, 100, 10, EventKind::LateFind, late_aux(0b1, 1, false), [3, 0x1000, pack_u16x4(2, 2, 4, 1), shape]),
            ev(2, 200, 20, EventKind::LateFind, late_aux(0b1, 1, false), [3, 0x1000, pack_u16x4(3, 3, 6, 2), shape]),
            ev(3, 300, 30, EventKind::MarkedFind, marked_aux(0b100, 2), [3, 0x1000, pack_u16x4(1, 0, 0, 0), shape]),
            ev(4, 400, 40, EventKind::SlotShownOther, 0, [5, 0x2000, 0x3000, payload::kin::SIZED]),
        ];
        let rows = stale_rows(&view(&[], &e));
        assert_eq!(rows[0].slot, 3);
        assert_eq!((rows[0].kinds, rows[0].frames, rows[0].most, rows[0].unsteady), ([2, 1, 0], 3, 6, 0));
        assert_eq!(rows[0].writers, vec!["ds".to_string(), "guard".to_string()]);
        assert_eq!((rows[1].slot, rows[1].frames), (5, 1));
        let v = stale(&view(&[], &e));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Warning);
        // (A slot shown another texture is by design: aside, not a find.)
        assert!(v[0].title.starts_with("Old bytes shown") && v[0].title.contains("1 texture in 1 slot (2 finds over 1 slot/address pair;"), "{}", v[0].title);
        assert!(v[0].cause.contains("most often written by ds"), "{}", v[0].cause);
        assert!(v[0].what.contains("old bytes for 3 to 6 frames"), "{}", v[0].what);
        assert!(v[0].what.contains("1 slot_shown_other events on 1 slot/address pairs (by design"), "{}", v[0].what);
        assert_eq!(v[0].frames, (10, 30));
        // Shown-other events alone: no verdict.
        assert!(stale(&view(&[], &e[3..])).is_empty());
        // (Lane tex-d5: the schedule's first step 300 frames after the upload
        // is a fill hold's release (session 1797643274): aside, not a find.)
        let mut with = e.clone();
        with.push(ev(5, 500, 50, EventKind::LateFind, late_aux(0b1, 0, true), [9, 0x9000, pack_u16x4(300, 1, 300, 1), shape]));
        assert!(is_hold_release(&with[4]) && !is_hold_release(&with[0]));
        let v = stale(&view(&[], &with));
        assert!(v[0].title.contains("1 texture in 1 slot (2 finds"), "{}", v[0].title);
        assert!(v[0].what.contains("1 releases of the fill hold"), "{}", v[0].what);
        assert!(v[0].steps.iter().any(|s| s.text.contains("256x256 format 98")), "{:?}", v[0].steps);
    }

    /// One stuck slot looked at 116 times reads as one texture in one slot
    /// first, its finds after (lane rw-coldon, 2026-12-20: the title once
    /// read "116 finds", which A/B comparisons took for 116 textures).
    #[test]
    fn a_stuck_slot_leads_with_textures_and_slots() {
        let e: Vec<EventRec> = (0..116u64)
            .map(|i| ev(i + 1, 100 + i, 10 + i as u32, EventKind::LateFind, late_aux(0b1, 1, false), [7, 0xd61d_0000, pack_u16x4(4, 2, 4, 1), 0]))
            .collect();
        let v = stale(&view(&[], &e));
        assert!(v[0].title.contains(": 1 texture in 1 slot (116 finds over 1 slot/address pair;"), "{}", v[0].title);
    }

    /// Finds past the schedule and marked finds are the looks keeping up,
    /// not textures shown wrong: an Info verdict, no headline (2026-12-18).
    #[test]
    fn textures_that_keep_changing_are_not_the_headline() {
        let e = vec![
            // Past the schedule: least 400, most 52576 (saturated); kept.
            ev(1, 100, 10, EventKind::LateFind, late_aux(0, payload::CHECK_UNSTEADY, true), [105, 0x1000, pack_u16x4(52576, 400, 52576, NONE16), 0]),
            // A marked find, guard 1 frame before.
            ev(2, 200, 20, EventKind::MarkedFind, marked_aux(0b100, 0), [7, 0x2000, pack_u16x4(143, 1, 0, 0), 0]),
            // A schedule step's late find kept in the unsteady ring is still a late find.
            ev(3, 300, 30, EventKind::LateFind, late_aux(0b100, 3, true), [9, 0x3000, pack_u16x4(90, 40, 40, 2), 0]),
        ];
        let v = stale(&view(&[], &e));
        let keys: Vec<&str> = v.iter().map(|v| v.key.as_str()).collect();
        assert_eq!(keys, ["texture:stale", "texture:changed_again"]);
        assert!(v[0].title.contains("1 texture in 1 slot (1 find over 1 slot/address pair;"), "{}", v[0].title);
        assert!(v[0].what.contains("old bytes for 40 to 40 frames"), "{}", v[0].what);
        assert!(v[0].what.contains("1 that keep changing") && v[0].what.contains("1 caught changed"), "{}", v[0].what);
        assert!(!v[0].what.contains("52576"), "{}", v[0].what);
        assert_eq!(v[1].severity, Severity::Info);
        assert!(v[1].title.starts_with("2 textures changed after upload"), "{}", v[1].title);
        // Without the late one: only the Info verdict.
        let v = stale(&view(&[], &e[..2]));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Info);
        // A per-frame slot: 3 late finds among 60 marked ones keeps changing.
        let mut e: Vec<EventRec> =
            (0..60).map(|k| ev(10 + k, 1_000 + k, 100, EventKind::MarkedFind, marked_aux(0, 0), [112, 0x5000, 0, 0])).collect();
        for k in 0..3 {
            e.push(ev(100 + k, 2_000 + k, 200, EventKind::LateFind, late_aux(0, 5, true), [112, 0x5000, pack_u16x4(900, 400, 797, NONE16), 0]));
        }
        let v = stale(&view(&[], &e));
        assert_eq!(v.len(), 1, "{v:#?}");
        assert_eq!(v[0].key, "texture:changed_again");
    }

    /// An imported log has no hold stand-ins: whether the hold acted is
    /// unknown, never "did not act"; a trace switch that was on is not
    /// advised again (2026-12-18).
    #[test]
    fn half_written_without_hold_records_says_unknown() {
        let e = vec![ev(1, 1_000, 10, EventKind::ReuploadSettled, 0, [7, 0xA000, 1, 8])];
        let v = half_written(&view(&[], &e));
        assert!(v[0].what.contains("unknown (not recorded in this log)"), "{}", v[0].what);
        assert!(!v[0].next.iter().any(|n| n.contains("did not act")), "{:?}", v[0].next);
        assert!(v[0].steps.iter().all(|s| !s.text.contains("hold acted")), "{:?}", v[0].steps);
        assert!(v[0].next.iter().any(|n| n.starts_with("MUD_REUPLOAD_TRACE=1 ")), "{:?}", v[0].next);
    }

    #[test]
    fn textures_rewritten_all_the_time_are_told_apart() {
        let mut e: Vec<EventRec> =
            (0..150u64).map(|k| ev(k + 1, k * 1_000, k as u32, EventKind::ReuploadSettled, 0, [113, 0xD000, 1, 8])).collect();
        e.push(ev(500, 200_000, 300, EventKind::ReuploadSettled, 0, [7, 0xA000, 1, 2]));
        let v = half_written(&view(&[], &e));
        let keys: Vec<&str> = v.iter().map(|v| v.key.as_str()).collect();
        assert_eq!(keys, ["texture:half_written", "texture:rewritten_constantly"]);
        assert!(v[0].title.starts_with("1 upload of 1 texture"), "{}", v[0].title);
        assert!(v[1].title.starts_with("1 texture is rewritten"), "{}", v[1].title);
        // Only the rewritten one: no half-written verdict.
        let v = half_written(&view(&[], &e[..150]));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Info);
    }

    #[test]
    fn writers_from_log_lines() {
        assert_eq!(
            writer_field("slot=1 frames_after_upload=553 writer=ds 38f ago, notice 3f ago, pager 38f ago kept_unsteady=true dropped_before=0")
                .as_deref(),
            Some("ds, notice, pager")
        );
        assert_eq!(writer_field("differs=yes writer=\"ds 1f ago\" dropped_before=0").as_deref(), Some("ds"));
        assert_eq!(writer_field("coming_now=no writer=\"none known\" dropped_before=0"), None);
        assert_eq!(writer_field("writer=guard"), Some("guard".into()));
        assert_eq!(writer_field("no writer here"), None);
    }

    #[test]
    fn long_stand_ins_and_never_ended() {
        let mut f = FrameRec::ZERO;
        f.set(crate::schema::Col::Frame, 2_000);
        f.set(crate::schema::Col::TimeUs, 30_000_000);
        let frames = [f];
        let e = vec![
            ev(1, 1_000_000, 60, EventKind::StandInBegin, 0, [4, 0x10, stand_in::GRAY, 2]),
            ev(2, 1_500_000, 90, EventKind::StandInEnd, 0, [4, 0x10, 30, 500_000]),
            ev(3, 2_000_000, 120, EventKind::StandInBegin, 0, [8, 0x20, stand_in::GRAY, 2]),
            ev(4, 7_000_000, 420, EventKind::StandInEnd, 0, [8, 0x20, 300, 5_000_000]),
            ev(5, 10_000_000, 600, EventKind::StandInBegin, 0, [9, 0x30, stand_in::NULL, 4]),
        ];
        let spans = stand_in_spans(&view(&frames, &e));
        assert_eq!(spans.len(), 3);
        assert!(!spans[2].ended);
        assert_eq!(spans[2].held_us, 20_000_000);
        assert_eq!(spans[1].what(), "gray (upload)");
        let v = stand_ins(&view(&frames, &e));
        assert_eq!(v.len(), 1);
        assert!(v[0].title.starts_with("2 stand-ins"), "{}", v[0].title);
        assert!(v[0].what.contains("1 never ended"), "{}", v[0].what);
        assert!(v[0].what.contains("null view (gone)"), "{}", v[0].what);
        assert_eq!(v[0].severity, Severity::Problem);
    }

    /// Lane cars-2b: a hold's end says how it ended; the census's wait
    /// event names what a gray one waits for.
    #[test]
    fn holds_end_how_and_gray_waits() {
        let mut f = FrameRec::ZERO;
        f.set(crate::schema::Col::Frame, 2_000);
        f.set(crate::schema::Col::TimeUs, 30_000_000);
        let frames = [f];
        let swept = stand_in::HELD as u16 | stand_in::END_SWEPT << stand_in::END_HOW_SHIFT;
        let wait = EventRec { id: 3, us: 4_000_000, frame: 200, kind: stand_in::GRAY_WAIT_CODE, p: [8, 1, 0, 2_000], ..EventRec::default() };
        let e = vec![
            ev(1, 1_000_000, 60, EventKind::StandInBegin, 0, [4, 0x10, stand_in::HELD, stand_in::FILL_BASE + 1]),
            ev(2, 2_000_000, 120, EventKind::StandInBegin, 0, [8, 0x20, stand_in::GRAY, 1]),
            wait,
            ev(4, 5_000_000, 300, EventKind::StandInEnd, swept, [4, 0x10, 7, 4_000_000]),
        ];
        let spans = stand_in_spans(&view(&frames, &e));
        let held = spans.iter().find(|s| s.slot == 4).unwrap();
        assert_eq!(held.end_how, stand_in::END_SWEPT);
        let gray = spans.iter().find(|s| s.slot == 8).unwrap();
        assert_eq!((gray.wait, gray.ended), (1, false));
        let v = stand_ins(&view(&frames, &e));
        assert!(v[0].what.contains("released at the cap with no look 1"), "{}", v[0].what);
        assert!(v[0].what.contains("gray (written): 1 (waits for the title's record there is no view"), "{}", v[0].what);
        assert!(v[0].cause.contains("freed"), "{}", v[0].cause);
    }
}
