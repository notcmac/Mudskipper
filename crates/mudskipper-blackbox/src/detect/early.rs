//! `stale_gpu_data` (2026-12-18): passes that read what other passes' shaders
//! wrote before the bytes were where they read them (the GPU crate's
//! `host::early`, `MUD_EARLY_READS=2`): a host copy of title memory other
//! than the one written through, brought up to date from title memory while
//! the write was still on the card. Instances, transforms and depth read so
//! are last frame's: colour flashes, black or missing cars, stretched meshes,
//! flashing shadows. From the [`EventKind::ReadTooEarly`] events (`aux` low
//! byte the kind, [`HANDLED`] set where `MUD_SHADER_WRITES_SHARED` had put
//! the bytes there) and the [`EventKind::EarlyTally`] counts (a second each).

use super::{Severity, Step, Verdict, View};
use crate::schema::{Col, EventKind, StrId};
use std::collections::{BTreeMap, HashMap};

/// `aux` bit of a ReadTooEarly event: the read was handled (not stale).
pub const HANDLED: u16 = 0x100;
/// `aux` bit of a ReadTooEarly event: read through a loose window (a copy
/// of title memory outside buffers), which `MUD_SHADER_WRITES_SHARED=3`
/// reaches and `=2` does not (lane cars-2c, 2026-12-18).
pub const WINDOW: u16 = 0x200;
/// `aux` bit of a ReadTooEarlyOf event (290): the writer was a copy at its
/// place (the title's copy command), not a program (lane rw-stalegpu).
pub const PLACED: u16 = 0x400;
/// `aux` bit of a ReadTooEarlyOf event (290): the read itself had no
/// program named; the text is the one learned for the same pair of host
/// copies while programs were noted (`MUD_EARLY_NAMES`; lane rw-moves2).
pub const NAMED_EARLIER: u16 = 0x800;
/// The kinds whose writer is a copy at its place (`host::early`'s
/// `PLACED`, `PLACED_FLYING`): `MUD_PLACED_MOVES` moves their reads.
const PLACED_KINDS: [u16; 2] = [0, 1];
/// What the verdict suggests while the forward does not reach the loose windows.
const TRY_3: &str = "Try MUD_SHADER_WRITES_SHARED=3: the writer's list copies its bytes on the card into every title buffer's copy \
                     and every loose window holding them (most stale readers read through a 4 MiB window)";

/// `aux` bits of the early kind (the GPU crate's `host::early::KINDS`).
pub const KIND: u16 = 0xFF;

/// The kinds, as `host::early` names them (by `aux & KIND`).
pub const KINDS: [&str; 8] = [
    "through another host copy, what a copy at its place earlier in the submission put",
    "through another host copy, what a copy at its place in a flight put",
    "through another host copy, what a flight's shaders write",
    "through another host copy, what shaders earlier in the submission write",
    "by a fill of upload memory, what shaders earlier in the submission write",
    "by a texture, what shaders earlier in the submission write",
    "by a step of ours, what a flight's shaders write",
    "by a title copy or a step of ours, what shaders earlier in the submission write",
];

/// The detector.
pub fn stale_reads(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<_> = view.events_of(EventKind::ReadTooEarly).collect();
    // The tallies count every one (the events stop at 200 a second).
    let tallies: Vec<_> = view.events_of(EventKind::EarlyTally).collect();
    let left_col: u64 = tallies.iter().map(|e| e.p[0]).sum();
    let handled_col: u64 = tallies.iter().map(|e| e.p[1]).sum();
    let forwards: u64 = tallies.iter().map(|e| e.p[2]).sum();
    // The forward's skips (schema 3; 2026-12-18): shader writes it planned
    // nothing for, so reads of them are not covered.
    let sum = |c: Col| view.frames.iter().map(|f| f.get(c)).sum::<u64>();
    let (no_holder, holder_writer, planned) = (sum(Col::SharedSkipNoHolder), sum(Col::SharedSkipHolderWriter), sum(Col::SharedPlanned));
    let skipped = no_holder + holder_writer;
    let skip_text = format!(
        "{skipped} shader writes not forwarded ({no_holder} no holder / {holder_writer} holder is the writer; {planned} planned)"
    );
    if events.is_empty() && left_col == 0 && handled_col == 0 {
        if skipped == 0 {
            return Vec::new();
        }
        let mut v = Verdict::new(Severity::Warning, format!("{skipped} GPU writes not forwarded to other host copies"));
        v.what = format!("{skip_text}; no reads too early were recorded, so whether those writes were read stale is not known.");
        v.cause = "the forward found no host copy holding the written bytes, or the only holder is the writer's own".into();
        v.confidence = 0.6;
        if let (Some(a), Some(b)) = (
            view.frames.iter().find(|f| f.get(Col::SharedSkipNoHolder) + f.get(Col::SharedSkipHolderWriter) > 0),
            view.frames.iter().rev().find(|f| f.get(Col::SharedSkipNoHolder) + f.get(Col::SharedSkipHolderWriter) > 0),
        ) {
            v.frames = (a.frame(), b.frame());
            v.us = (a.time_us(), b.time_us());
        }
        v.next.push("MUD_EARLY_READS=2 counts the reads of GPU-written data that came too early".into());
        v.key = "stale_gpu_data:not_forwarded".into();
        return vec![v];
    }
    // Program names by hash, from any event that carries both (the name
    // is interned once; 2026-12-18).
    let mut names: HashMap<u64, &str> = HashMap::new();
    for e in view.events.iter().filter(|e| e.kind == EventKind::ReadTooEarly as u16 || e.kind == EventKind::SlotRewritten as u16) {
        if let Some(n) = view.string(StrId(e.text)).filter(|n| !n.is_empty()) {
            names.entry(e.p[3]).or_insert(n);
        }
    }
    // By reader program: (left, handled, first event, last event, writers).
    let mut by: BTreeMap<String, (u64, u64, usize, usize, BTreeMap<String, u64>)> = BTreeMap::new();
    // (Readers and writers logged by their shaders' hashes are named from
    // the draw tables, `super::cars::Names`; Stage 2, 2026-12-18.)
    let programs = super::cars::Names::of(view);
    // The resources of each read (ReadTooEarlyOf, 290, by the read's event;
    // lane rw-stalegpu): a reader with no program is named by them.
    let of: HashMap<u64, &crate::schema::EventRec> = view.events_of(EventKind::ReadTooEarlyOf).filter(|o| o.p[3] != 0).map(|o| (o.p[3], o)).collect();
    for (i, e) in events.iter().enumerate() {
        let reader = view
            .string(StrId(e.text))
            .filter(|n| !n.is_empty())
            .or_else(|| names.get(&e.p[3]).copied())
            .map_or_else(
                // (The hash of no name: the reading draw's program had none.)
                || {
                    if e.p[3] != crate::payload::fnv64(&[]) {
                        format!("program {:016x}", e.p[3])
                    } else if let Some(o) = of.get(&e.id) {
                        // (Lane rw-moves2: the name learned for the pair
                        // while programs were noted, said as such.)
                        match view.string(StrId(o.text)).filter(|n| !n.is_empty() && o.aux & NAMED_EARLIER != 0) {
                            Some(n) => format!("{} (named earlier), through {}", programs.rename(n.to_owned()), copy_name(o)),
                            None => format!("a program not named, through {}", copy_name(o)),
                        }
                    } else {
                        "an unnamed program".to_string()
                    }
                },
                str::to_owned,
            );
        let reader = programs.rename(reader);
        let writer = if e.aux & crate::schema::AUX_NOTE != 0 { view.note(e.id).unwrap_or("").to_owned() } else { String::new() };
        let writer = if writer.is_empty() { writer } else { programs.rename(writer) };
        let entry = by.entry(reader).or_insert((0, 0, i, i, BTreeMap::new()));
        if e.aux & HANDLED != 0 {
            entry.1 += 1;
        } else {
            entry.0 += 1;
        }
        entry.3 = i;
        if !writer.is_empty() {
            *entry.4.entry(writer).or_default() += 1;
        }
    }
    let left_ev: u64 = by.values().map(|b| b.0).sum();
    let handled_ev: u64 = by.values().map(|b| b.1).sum();
    let left = left_col.max(left_ev);
    let handled = handled_col.max(handled_ev);
    let frames = view.frames.len().max(1) as f64;
    let shared_on =
        tallies.iter().any(|e| e.aux & 1 != 0) || view.switch("MUD_SHADER_WRITES_SHARED").is_some_and(|v| matches!(v.trim(), "1" | "2" | "3"));
    // Stale reads through a loose window (lane cars-2c): the events' bit,
    // or the appended column where the events were capped.
    let window_ev = events.iter().filter(|e| e.aux & WINDOW != 0 && e.aux & HANDLED == 0).count() as u64;
    let window_left = window_ev.max(sum(Col::CarsWindowReadsLeft));
    let mut out = Vec::new();
    // The reader that read stale most.
    let mut readers: Vec<_> = by.iter().filter(|(_, b)| b.0 > 0).collect();
    readers.sort_by_key(|(_, b)| std::cmp::Reverse(b.0));
    if left > 0 {
        let worst = readers.first().map_or("an unnamed pass", |(name, _)| name.as_str());
        let sev = if left as f64 / frames >= 1.0 || left >= 200 { Severity::Problem } else { Severity::Warning };
        let mut v = Verdict::new(sev, format!("stale GPU-written data read by {worst}"));
        let names: Vec<String> = readers.iter().take(6).map(|(n, b)| format!("{n} ({}x)", b.0)).collect();
        v.what = format!(
            "{left} reads of what shaders wrote through another host copy found the bytes not there yet ({:.2} a frame), {handled} \
             handled by MUD_SHADER_WRITES_SHARED or MUD_PLACED_MOVES; readers: {}",
            left as f64 / frames,
            if names.is_empty() { "not named".to_owned() } else { names.join(", ") }
        );
        v.cause = "a pass writes title memory through one host copy (a view's own bytes) and a later pass reads the same bytes \
                   through another (the title buffer's), brought up to date from title memory before the write landed"
            .into();
        v.confidence = 0.75;
        let cited: Vec<_> = events.iter().filter(|e| e.aux & HANDLED == 0).take(8).collect();
        if let (Some(a), Some(b)) = (cited.first(), cited.last()) {
            v.frames = (a.frame.into(), b.frame.into());
            v.us = (a.us, b.us);
        } else if let (Some(a), Some(b)) = (tallies.iter().find(|e| e.p[0] > 0), tallies.iter().rev().find(|e| e.p[0] > 0)) {
            v.frames = (a.frame.into(), b.frame.into());
            v.us = (a.us, b.us);
        }
        for e in cited {
            v.events.push(e.id);
            let kind = KINDS.get(usize::from(e.aux & KIND)).copied().unwrap_or("of another kind");
            let writer = if e.aux & crate::schema::AUX_NOTE != 0 { view.note(e.id).unwrap_or("") } else { "" };
            v.steps.push(Step {
                us: e.us,
                frame: e.frame.into(),
                text: format!(
                    "read {:#x}+{:#x} {kind}, write {:#x}+{:#x}{}",
                    e.p[0],
                    e.p[2] & 0xFFFF_FFFF,
                    e.p[1],
                    e.p[2] >> 32,
                    if writer.is_empty() { String::new() } else { format!(" by {writer}") }
                ),
            });
        }
        if let Some((_, b)) = readers.first() {
            let writers: Vec<String> = b.4.iter().map(|(w, n)| format!("{w} ({n}x)")).collect();
            if !writers.is_empty() {
                v.what.push_str(&format!("; its writers: {}", writers.join(", ")));
            }
        }
        // Reads of what a copy at its place put (the title's copy command,
        // not shaders): the forward does not cover them, a move does (lane
        // rw-stalegpu, MUD_PLACED_MOVES).
        let unhandled = events.iter().filter(|e| e.aux & HANDLED == 0);
        let placed_left = unhandled.clone().filter(|e| PLACED_KINDS.contains(&(e.aux & KIND))).count();
        if placed_left > 0 {
            v.next.push(format!(
                "{placed_left} of the {} stale reads recorded are of what a copy at its place in a list put (not shaders): \
                 MUD_PLACED_MOVES=1 has our list in front of the reading submission copy those bytes on the card, nothing waiting \
                 (detector stale_gpu_resource names the host copies)",
                unhandled.count()
            ));
        }
        if shared_on {
            v.next.push(
                "MUD_SHADER_WRITES_SHARED is on: these reads go through a copy the forward does not reach (another view's own bytes, \
                 a window), or the list writes both copies; see the run log's 'shader writes seen through the other host copy' line"
                    .into(),
            );
            // (Mode 3: EarlyTally `aux` bit 2; lane cars-2c, 2026-12-18.)
            let windows = tallies.iter().any(|e| e.aux & 4 != 0) || view.switch("MUD_SHADER_WRITES_SHARED").is_some_and(|v| v.trim() == "3");
            if windows {
                if window_left > 0 {
                    v.next.push(format!(
                        "{window_left} of the stale reads went through a loose window although MUD_SHADER_WRITES_SHARED=3 reaches windows: \
                         a window made after the writer's list closed in the same submission, or one left with a why \
                         (lane_cars_window_reads_left)"
                    ));
                }
            } else {
                v.next.push(TRY_3.into());
            }
        } else {
            v.next.push(format!("{TRY_3} (with MUD_EARLY_READS=2 to count)"));
        }
        if window_left > 0 {
            v.what.push_str(&format!("; {window_left} of the stale reads through a loose window"));
        }
        if tallies.is_empty() {
            v.missing.push("early_tally events (a build before 2026-12-18): the read_too_early events only, capped at 200 a second".into());
        } else {
            v.what.push_str(&format!("; forwards made: {forwards}"));
        }
        if skipped > 0 {
            v.what.push_str(&format!("; {skip_text}"));
        }
        v.key = format!("stale_gpu_data:{worst}");
        out.push(v);
    }
    if handled > 0 && left == 0 {
        let mut v = Verdict::new(
            if skipped > 0 { Severity::Warning } else { Severity::Info },
            if skipped > 0 {
                format!("GPU-written data was forwarded in time where planned; {skipped} writes not forwarded")
            } else {
                "GPU-written data read through another host copy was forwarded in time".to_string()
            },
        );
        v.what = format!(
            "{handled} reads ({:.2} a frame) found the bytes a forward of MUD_SHADER_WRITES_SHARED put there; {}",
            handled as f64 / frames,
            if skipped > 0 {
                format!("none recorded stale, but {skip_text}: reads of those are not covered")
            } else {
                "none stale".to_string()
            }
        );
        v.cause = "MUD_SHADER_WRITES_SHARED copied the writes on the card at the writer's list end".into();
        v.confidence = 0.9;
        v.key = "stale_gpu_data:handled".into();
        out.push(v);
    }
    out
}

/// What the line may spend on `MUD_PLACED_MOVES` a frame before the verdict
/// says so (lane rw-moves2's aim).
const MOVES_COST_MS: f64 = 0.05;

/// Why moves were left, from the stale_move_tally events' notes ("reason:
/// n; ..."), the most first (lane rw-moves2).
fn left_reasons(view: &View<'_>, tallies: &[&crate::schema::EventRec]) -> Vec<(String, u64)> {
    count_reasons(tallies.iter().filter(|e| e.aux & crate::schema::AUX_NOTE != 0).filter_map(|e| view.note(e.id)))
}

/// [`left_reasons`] of the notes (pure).
fn count_reasons<'a>(notes: impl Iterator<Item = &'a str>) -> Vec<(String, u64)> {
    let mut by: BTreeMap<String, u64> = BTreeMap::new();
    for note in notes {
        for part in note.split("; ") {
            if let Some((why, n)) = part.rsplit_once(": ")
                && let Ok(n) = n.trim().parse::<u64>()
            {
                *by.entry(why.to_owned()).or_default() += n;
            }
        }
    }
    let mut out: Vec<(String, u64)> = by.into_iter().collect();
    out.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    out
}

/// A ReadTooEarlyOf event's host copy read through, in words.
fn copy_name(o: &crate::schema::EventRec) -> String {
    let [read_len, _] = crate::payload::unpack_u32x2(o.p[2]);
    let what = if o.aux & WINDOW != 0 { "the loose window" } else { "the host copy" };
    format!("{what} {:#x}+{}", o.p[0], size(read_len))
}

/// Bytes in words (KiB / MiB where whole enough).
fn size(n: u64) -> String {
    if n >= 1 << 20 && n.is_multiple_of(1 << 20) {
        format!("{} MiB", n >> 20)
    } else if n >= 1 << 10 && n.is_multiple_of(1 << 10) {
        format!("{} KiB", n >> 10)
    } else {
        format!("{n:#x} bytes")
    }
}

/// Lane rw-stalegpu (2026-12-20), `stale_gpu_resource` (detector 185):
/// the reads too early by the resources they are of, from the
/// [`EventKind::ReadTooEarlyOf`] events (290): which host copy was written
/// through (a buffer's, by a copy at its place or by shaders) and which one
/// read the bytes before they were there (most often a 4 MiB loose window),
/// with the reading programs where named (`MUD_EARLY_NAMES`), and what
/// `MUD_PLACED_MOVES` moved on the card (`stale_move_tally`, 291). Warning
/// with stale reads left, Info when all were handled or moved.
pub fn stale_resources(view: &View<'_>) -> Vec<Verdict> {
    let ofs: Vec<_> = view.events_of(EventKind::ReadTooEarlyOf).collect();
    let tallies: Vec<_> = view.events_of(EventKind::StaleMoveTally).collect();
    let (moved, bytes, left_moves): (u64, u64, u64) =
        tallies.iter().fold((0, 0, 0), |(m, b, l), e| (m + e.p[0], b + crate::payload::unpack_u32x2(e.p[1])[0], l + e.p[2]));
    // Lane rw-moves3: of the moves, those held on their window (not
    // declared written: no snapshot, fetch or landing); 0 before.
    let held: u64 = tallies.iter().map(|e| crate::payload::unpack_u32x2(e.p[1])[1]).sum();
    // Lane rw-moves2: the line's time on the moves (µs, over the frames the
    // tallies say: `aux` bits 1-14; none before), and why moves were left.
    let (cost_us, cost_frames) = tallies.iter().fold((0u64, 0u64), |(c, f), e| {
        (c + crate::payload::unpack_u32x2(e.p[3])[1], f + u64::from(e.aux >> 1 & 0x3FFF))
    });
    let reasons = left_reasons(view, &tallies);
    let moves_on = tallies.iter().any(|e| e.aux & 1 != 0) || view.switch("MUD_PLACED_MOVES").is_some_and(|v| !matches!(v.trim(), "" | "0"));
    if ofs.is_empty() && moved + left_moves == 0 {
        return Vec::new();
    }
    // By (written copy, read copy, placed): stale, handled, programs, first and last event.
    type Pair = (u64, u64, BTreeMap<String, u64>, usize, usize);
    let mut pairs: BTreeMap<(u64, u64, bool, bool), Pair> = BTreeMap::new();
    let programs = super::cars::Names::of(view);
    for (i, o) in ofs.iter().enumerate() {
        let key = (o.p[1], o.p[0], o.aux & PLACED != 0, o.aux & WINDOW != 0);
        let entry = pairs.entry(key).or_insert((0, 0, BTreeMap::new(), i, i));
        if o.aux & HANDLED != 0 {
            entry.1 += 1;
        } else {
            entry.0 += 1;
            entry.4 = i;
        }
        if let Some(name) = view.string(StrId(o.text)).filter(|n| !n.is_empty()) {
            let name = programs.rename(name.to_owned());
            let name = if o.aux & NAMED_EARLIER != 0 { format!("{name} (named earlier)") } else { name };
            *entry.2.entry(name).or_default() += 1;
        }
    }
    let sizes: HashMap<(u64, u64), (u64, u64)> = ofs
        .iter()
        .map(|o| {
            let [r, w] = crate::payload::unpack_u32x2(o.p[2]);
            ((o.p[1], o.p[0]), (w, r))
        })
        .collect();
    let stale: u64 = pairs.values().map(|p| p.0).sum();
    let handled: u64 = pairs.values().map(|p| p.1).sum();
    let mut ranked: Vec<_> = pairs.iter().collect();
    ranked.sort_by_key(|(_, p)| std::cmp::Reverse((p.0, p.1)));
    let say = |(&(written, read, placed, window), p): (&(u64, u64, bool, bool), &Pair)| {
        let (wl, rl) = sizes.get(&(written, read)).copied().unwrap_or_default();
        let named: Vec<String> = p.2.iter().map(|(n, c)| format!("{n} ({c}x)")).collect();
        format!(
            "{} {written:#x}+{} read through {} {read:#x}+{}: {} stale, {} handled; programs: {}",
            if placed { "a copy at its place into" } else { "shaders writing" },
            size(wl),
            if window { "the loose window" } else { "the host copy" },
            size(rl),
            p.0,
            p.1,
            if named.is_empty() { "not named".to_owned() } else { named.join(", ") }
        )
    };
    let severity = if stale > 0 { Severity::Warning } else { Severity::Info };
    let title = match ranked.first() {
        Some(&(&(written, read, placed, window), p)) if p.0 > 0 => format!(
            "stale reads: {} {written:#x} read through {} {read:#x}",
            if placed { "a copy at its place into" } else { "shaders' writes to" },
            if window { "the loose window" } else { "the host copy" }
        ),
        _ if moved > 0 => format!("{moved} reads elsewhere moved on the card in time (MUD_PLACED_MOVES)"),
        _ => "reads of GPU-written data by resource: none stale".to_owned(),
    };
    let mut v = Verdict::new(severity, title);
    let lines: Vec<String> = ranked.iter().take(6).map(|&(k, p)| say((k, p))).collect();
    v.what = format!(
        "{stale} stale and {handled} handled reads recorded with their resources (capped at 200 a second); {}{}",
        if lines.is_empty() { "none named".to_owned() } else { lines.join("; ") },
        if moved + left_moves > 0 {
            format!("; MUD_PLACED_MOVES moved {moved} reads on the card ({:.1} KiB), {left_moves} left as before", bytes as f64 / 1024.0)
        } else {
            String::new()
        }
    );
    if held > 0 {
        v.what.push_str(&format!("; {held} of the moves held on their window (not declared written)"));
    } else if moved > 0 && cost_frames > 0 {
        v.next.push(
            "the moves were declared shader writes of their window (a build before lane rw-moves3): each was snapshotted, fetched \
             back and landed; a newer build holds them on the window instead"
                .into(),
        );
    }
    if !reasons.is_empty() {
        let said: Vec<String> = reasons.iter().map(|(why, n)| format!("{why} ({n}x)")).collect();
        v.what.push_str(&format!("; left because: {}", said.join(", ")));
    }
    if cost_frames > 0 {
        let per_frame = cost_us as f64 / 1000.0 / cost_frames as f64;
        v.what.push_str(&format!("; the line spent {per_frame:.3} ms a frame on the moves (the look, and the takings for them alone)"));
        if per_frame >= MOVES_COST_MS {
            v.next.push(format!(
                "the moves cost the line {per_frame:.3} ms a frame (aim: under {MOVES_COST_MS} ms): see the run log's 'moved on the card \
                 with nothing waiting' line and the steps-on-the-card planning line"
            ));
        }
    }
    v.cause = "the written host copy and the one read are different copies of the same title memory: the read's copy is \
               brought up to date from title memory, which takes the write only when its flight lands"
        .into();
    v.confidence = 0.8;
    if let Some((_, p)) = ranked.first() {
        let (a, b) = (ofs[p.3], ofs[p.4]);
        v.frames = (a.frame.into(), b.frame.into());
        v.us = (a.us, b.us);
    }
    for o in ofs.iter().filter(|o| o.aux & HANDLED == 0).take(8) {
        v.events.push(o.id);
        let [r, w] = crate::payload::unpack_u32x2(o.p[2]);
        v.steps.push(Step {
            us: o.us,
            frame: o.frame.into(),
            text: format!(
                "{} {:#x}+{} read through {:#x}+{} ({})",
                if o.aux & PLACED != 0 { "copy at its place into" } else { "shader write to" },
                o.p[1],
                size(w),
                o.p[0],
                size(r),
                KINDS.get(usize::from(o.aux & KIND)).copied().unwrap_or("of another kind")
            ),
        });
    }
    let placed_stale: u64 = pairs.iter().filter(|(k, _)| k.2).map(|(_, p)| p.0).sum();
    if placed_stale > 0 && !moves_on {
        v.next.push("MUD_PLACED_MOVES=1 moves these reads on the card (a copy out of the written host copy into the one read, behind the write on the queue; nothing waits)".into());
    } else if placed_stale > 0 {
        v.next.push(format!(
            "MUD_PLACED_MOVES is on and {placed_stale} reads of a copy at its place were left stale ({left_moves} moves the card could not take): \
             see the run log's 'moved on the card with nothing waiting' line"
        ));
    }
    if ofs.iter().all(|o| view.string(StrId(o.text)).is_none_or(str::is_empty)) && stale > 0 {
        v.missing.push("the reading programs: none named (MUD_EARLY_NAMES=0, or a build before lane rw-stalegpu)".into());
    }
    v.key = "stale_gpu_resource".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;
    use crate::schema::{Col, EventRec, FrameRec};

    fn early(id: u64, frame: u32, aux: u16) -> EventRec {
        EventRec {
            id,
            us: u64::from(frame) * 16_000,
            frame,
            kind: EventKind::ReadTooEarly as u16,
            aux,
            p: [0xda4df0000, 0xda4e86000, crate::payload::pack_u32x2(0x12ffc8, 0x8000), 7],
            ..EventRec::default()
        }
    }

    fn tally(id: u64, frame: u32, stale: u64, handled: u64, on: bool) -> EventRec {
        EventRec {
            id,
            us: u64::from(frame) * 16_000,
            frame,
            kind: EventKind::EarlyTally as u16,
            aux: u16::from(on),
            p: [stale, handled, 4, 4096],
            ..EventRec::default()
        }
    }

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

    fn run(f: &[FrameRec], e: &[EventRec]) -> Vec<Verdict> {
        stale_reads(&View { frames: f, events: e, history: &[], source: Source::None, online: false })
    }

    #[test]
    fn nothing_without_reads() {
        assert!(run(&frames(10), &[]).is_empty());
    }

    #[test]
    fn stale_reads_are_a_problem_naming_the_reader() {
        let e = [early(1, 3, 2), early(2, 4, 3), early(3, 5, 2 | HANDLED), tally(4, 9, 250, 10, false)];
        let v = run(&frames(10), &e);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Problem);
        assert!(v[0].title.starts_with("stale GPU-written data read by program 0000000000000007"), "{}", v[0].title);
        assert!(v[0].what.contains("250 reads") && v[0].what.contains("10 handled"), "{}", v[0].what);
        assert_eq!(v[0].events, vec![1, 2]);
        assert!(v[0].steps[0].text.contains("what a flight's shaders write") && v[0].steps[0].text.contains("0x8000"), "{}", v[0].steps[0].text);
        assert!(v[0].next[0].contains("MUD_SHADER_WRITES_SHARED=3"), "{:?}", v[0].next);
        assert!(v[0].missing.is_empty() && v[0].what.contains("forwards made: 4"), "{}", v[0].what);
        // With the switch on, the next step says what the forward misses.
        let e = [early(1, 3, 2), tally(4, 9, 250, 10, true)];
        assert!(run(&frames(10), &e)[0].next[0].contains("is on"));
    }

    /// Writes the forward skipped are said, never "none left" (2026-12-18).
    #[test]
    fn writes_not_forwarded_are_counted() {
        let mut f = frames(10);
        f[4].set(Col::SharedSkipNoHolder, 3);
        f[5].set(Col::SharedSkipHolderWriter, 2);
        f[5].set(Col::SharedPlanned, 7);
        let v = run(&f, &[]);
        assert_eq!((v.len(), v[0].severity), (1, Severity::Warning));
        assert!(v[0].what.contains("5 shader writes not forwarded (3 no holder / 2 holder is the writer; 7 planned)"), "{}", v[0].what);
        assert_eq!(v[0].frames, (5, 6));
        let v = run(&f, &[early(1, 3, 2 | HANDLED), tally(2, 9, 0, 3, true)]);
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].what.contains("not covered") && !v[0].what.contains("none stale"), "{}", v[0].what);
    }

    /// Mode 2 with stale reads through loose windows suggests =3; under =3
    /// the window reads still left are said apart (lane cars-2c).
    #[test]
    fn stale_reads_through_windows_suggest_mode_3() {
        let mode2 = |id, frame| EventRec { aux: 3, ..tally(id, frame, 20, 0, true) };
        let e = [early(1, 3, 2 | WINDOW), early(2, 4, 3), mode2(3, 9)];
        let v = run(&frames(10), &e);
        assert!(v[0].next.iter().any(|n| n.contains("MUD_SHADER_WRITES_SHARED=3")), "{:?}", v[0].next);
        assert!(v[0].what.contains("1 of the stale reads through a loose window"), "{}", v[0].what);
        let mode3 = |id, frame| EventRec { aux: 7, ..tally(id, frame, 2, 18, true) };
        let mut f = frames(10);
        f[3].set(Col::CarsWindowReadsLeft, 2);
        let v = run(&f, &[early(1, 3, 2 | WINDOW), mode3(2, 9)]);
        assert!(!v[0].next.iter().any(|n| n.starts_with("Try MUD_SHADER_WRITES_SHARED=3")), "{:?}", v[0].next);
        assert!(v[0].next.iter().any(|n| n.starts_with("2 of the stale reads went through a loose window")), "{:?}", v[0].next);
    }

    #[test]
    fn all_handled_is_said_plainly() {
        let v = run(&frames(10), &[early(1, 3, 2 | HANDLED), tally(2, 9, 0, 3, true)]);
        assert_eq!((v.len(), v[0].severity), (1, Severity::Info));
        assert_eq!(v[0].key, "stale_gpu_data:handled");
    }

    /// The bench runs' case (lane rw-stalegpu): a copy at its place into a
    /// 0x5000-byte buffer, read through a 4 MiB loose window, by a program
    /// not named.
    fn of(id: u64, frame: u32, read: u64, aux: u16) -> EventRec {
        EventRec {
            id,
            us: u64::from(frame) * 16_000,
            frame,
            kind: EventKind::ReadTooEarlyOf as u16,
            aux,
            p: [0xdb2c00000, 0xdb2f91810, crate::payload::pack_u32x2(0x400000, 0x5000), read],
            ..EventRec::default()
        }
    }

    fn unnamed(id: u64, frame: u32, aux: u16) -> EventRec {
        EventRec { p: [0xdb2c00f20, 0xdb2f91810, crate::payload::pack_u32x2(0x3ef094, 0x5000), crate::payload::fnv64(&[])], ..early(id, frame, aux) }
    }

    #[test]
    fn an_unnamed_reader_is_named_by_its_resource() {
        let e = [unnamed(1, 3, 1 | WINDOW), of(2, 3, 1, 1 | WINDOW | PLACED), unnamed(3, 4, 1 | WINDOW)];
        let v = run(&frames(10), &e);
        assert!(v[0].title.contains("a program not named, through the loose window 0xdb2c00000+4 MiB"), "{}", v[0].title);
        assert!(v[0].next.iter().any(|n| n.contains("2 of the 2 stale reads") && n.contains("MUD_PLACED_MOVES=1")), "{:?}", v[0].next);
        // No resource event: as before.
        assert!(run(&frames(10), &[unnamed(1, 3, 1)])[0].title.ends_with("an unnamed program"));
    }

    fn resources(f: &[FrameRec], e: &[EventRec]) -> Vec<Verdict> {
        stale_resources(&View { frames: f, events: e, history: &[], source: Source::None, online: false })
    }

    #[test]
    fn stale_resources_name_the_copies_and_the_moves() {
        assert!(resources(&frames(10), &[]).is_empty());
        let e = [of(1, 3, 10, 1 | WINDOW | PLACED), of(2, 4, 11, 1 | WINDOW | PLACED)];
        let v = resources(&frames(10), &e);
        assert_eq!((v.len(), v[0].severity), (1, Severity::Warning));
        assert_eq!(v[0].title, "stale reads: a copy at its place into 0xdb2f91810 read through the loose window 0xdb2c00000");
        assert!(v[0].what.contains("0xdb2f91810+20 KiB read through the loose window 0xdb2c00000+4 MiB: 2 stale, 0 handled"), "{}", v[0].what);
        assert!(v[0].next[0].starts_with("MUD_PLACED_MOVES=1"), "{:?}", v[0].next);
        assert_eq!(v[0].missing.len(), 1);
        // Moved: handled, Info, the moves said.
        let tally = EventRec { id: 3, frame: 9, kind: EventKind::StaleMoveTally as u16, aux: 1, p: [2, 0xa000, 0, 1], ..EventRec::default() };
        let e = [of(1, 3, 10, 1 | WINDOW | PLACED | HANDLED), tally];
        let v = resources(&frames(10), &e);
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.starts_with("2 reads elsewhere moved"), "{}", v[0].title);
        assert!(v[0].what.contains("moved 2 reads on the card (40.0 KiB), 0 left"), "{}", v[0].what);
        assert!(!v[0].what.contains("the line spent"), "no cost before lane rw-moves2: {}", v[0].what);
    }

    /// Lane rw-moves2: the moves' cost on the line, from the tallies' frames
    /// (`aux` bits 1-14) and microseconds (`p[3]` high half), with a `next`
    /// at 0.05 ms a frame or more.
    #[test]
    fn the_moves_cost_is_said_per_frame() {
        let tally = |id, frames: u16, us: u64| EventRec {
            id,
            frame: 9,
            kind: EventKind::StaleMoveTally as u16,
            aux: 1 | frames << 1,
            p: [2, 0xa000, 1, crate::payload::pack_u32x2(0, us)],
            ..EventRec::default()
        };
        let e = [of(1, 3, 10, 1 | WINDOW | PLACED | HANDLED), tally(2, 60, 600), tally(3, 60, 600)];
        let v = resources(&frames(10), &e);
        assert!(v[0].what.contains("the line spent 0.010 ms a frame on the moves"), "{}", v[0].what);
        assert!(!v[0].next.iter().any(|n| n.starts_with("the moves cost")), "{:?}", v[0].next);
        let e = [of(1, 3, 10, 1 | WINDOW | PLACED | HANDLED), tally(2, 60, 150_000)];
        let v = resources(&frames(10), &e);
        assert!(v[0].what.contains("the line spent 2.500 ms a frame"), "{}", v[0].what);
        assert!(v[0].next.iter().any(|n| n.starts_with("the moves cost the line 2.500 ms a frame")), "{:?}", v[0].next);
        assert!(v[0].next.iter().any(|n| n.contains("declared shader writes of their window")), "{:?}", v[0].next);
        // Lane rw-moves3: held on the window (`bytes`' high half).
        let held = EventRec { p: [2, crate::payload::pack_u32x2(0xa000, 2), 0, crate::payload::pack_u32x2(0, 600)], ..tally(2, 60, 600) };
        let v = resources(&frames(10), &[of(1, 3, 10, 1 | WINDOW | PLACED | HANDLED), held]);
        assert!(v[0].what.contains("2 of the moves held on their window"), "{}", v[0].what);
        assert!(v[0].what.contains("(40.0 KiB)"), "{}", v[0].what);
        assert!(!v[0].next.iter().any(|n| n.contains("declared shader writes")), "{:?}", v[0].next);
    }

    /// The reasons moves were left, summed over the tallies' notes.
    #[test]
    fn left_reasons_are_summed_most_first() {
        let notes = ["a step of ours runs: 3; flights write it through two host copies: 1", "flights write it through two host copies: 4"];
        assert_eq!(
            count_reasons(notes.into_iter()),
            [("flights write it through two host copies".to_owned(), 5), ("a step of ours runs".to_owned(), 3)]
        );
        assert!(count_reasons(["", "nonsense"].into_iter()).is_empty());
    }
}
