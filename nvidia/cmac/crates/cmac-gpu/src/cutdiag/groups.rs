//! T8 of the cut plan (P11-N1, P11-M2; and PO-K4's 731a record maximum), `CMAC_CUT_DIAG`: the
//! group counts the card wrote into the records of indirect dispatches, read back from the card.
//! For every indirect dispatch in phase [`PHASE`] (the 32 gathers of the 38-group and the 32
//! local-light gathers) and every one of a watched program ([`WATCHED`]: HeatHaze 731a), the
//! records as the execution reads them and the count, copied after the execution into a buffer
//! the CPU reads ([`super::readback`], with a wait before for what the card wrote). Each landed
//! read-back adds the records' groups (x·y·z of each record up to the count) to its program's row
//! of the frame it was recorded in.
//!
//! Each window (`cut diag groups`): per program, the frames seen, groups a frame (mean and the
//! largest frame), records, the largest x of a record, frames over twice the mean; the phase's
//! sums. And with `CMAC_CARD_TIMES` (`crate::cardzones`), every stretch of [`STRETCH_MS`] or more
//! whose mark names a program: a `cut diag stretch` line with that program's groups in the frames
//! just before (at most [`MOST_STRETCHES`] a window), so a rare long stretch can be told from a
//! frame with more work. The black box's `cut_groups` (966, one per program) and `cut_stretch`
//! (967).

use std::collections::{HashMap, VecDeque};
use std::fmt::Write as _;
use std::sync::{Arc, Mutex};

/// The phase whose indirect dispatches are read back.
pub(crate) const PHASE: u8 = 11;
/// Programs read back in any phase: HeatHaze in-scattering (PO-K4).
pub(crate) const WATCHED: [u64; 1] = [0x731a_3917_1b56_8298];
/// Most record bytes read back an execution.
pub(crate) const MOST_RECORD_BYTES: u64 = 4096;
/// A stretch this long or longer is said.
pub(crate) const STRETCH_MS: f64 = 2.0;
const MOST_STRETCHES: u64 = 8;
/// Frames of rows kept.
const KEPT_FRAMES: usize = 240;

/// Whether an indirect dispatch of `program` in `phase` is read back.
pub(crate) fn wanted(program: u64, phase: Option<u8>) -> bool {
    phase == Some(PHASE) || WATCHED.contains(&program)
}

/// One program's work in one frame.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub(crate) struct Row {
    pub(crate) executions: u64,
    pub(crate) records: u64,
    pub(crate) groups: u64,
    pub(crate) max_x: u32,
}

/// The groups of records `bytes` (`stride` apart, the dispatch's x, y, z first in each), up to
/// `count` of them.
pub(crate) fn groups(bytes: &[u8], stride: u32, count: u32) -> Row {
    let mut row = Row { executions: 1, ..Row::default() };
    let stride = (stride as usize).max(12);
    let word = |at: usize| bytes.get(at..at + 4).map_or(0, |w| u32::from_le_bytes([w[0], w[1], w[2], w[3]]));
    for r in 0..count as usize {
        let at = r * stride;
        if at + 12 > bytes.len() {
            break;
        }
        let (x, y, z) = (word(at), word(at + 4), word(at + 8));
        row.records += 1;
        row.groups += u64::from(x) * u64::from(y) * u64::from(z);
        row.max_x = row.max_x.max(x);
    }
    row
}

/// A program's sums over the window.
#[derive(Default, Clone, Copy)]
struct Sums {
    frames: u64,
    executions: u64,
    records: u64,
    groups: u64,
    largest: u64,
    max_x: u32,
    over: u64,
}

struct State {
    /// Rows by frame (oldest first) and program.
    frames: VecDeque<(u64, HashMap<u64, Row>)>,
    phase_of: HashMap<u64, u8>,
    stretches: u64,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn landed(frame: u64, program: u64, phase: u8, row: Row) {
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let s = guard.get_or_insert_with(|| State { frames: VecDeque::new(), phase_of: HashMap::new(), stretches: 0 });
    s.phase_of.insert(program, phase);
    let at = match s.frames.iter().position(|(f, _)| *f == frame) {
        Some(at) => at,
        None => {
            // (Read-backs land in submission order: a frame older than the oldest kept is dropped.)
            if s.frames.front().is_some_and(|(f, _)| frame < *f) && s.frames.len() >= KEPT_FRAMES {
                return;
            }
            let at = s.frames.iter().position(|(f, _)| *f > frame).unwrap_or(s.frames.len());
            s.frames.insert(at, (frame, HashMap::new()));
            at
        }
    };
    let r = s.frames[at].1.entry(program).or_default();
    r.executions += row.executions;
    r.records += row.records;
    r.groups += row.groups;
    r.max_x = r.max_x.max(row.max_x);
    while s.frames.len() > KEPT_FRAMES {
        s.frames.pop_front();
    }
}

/// What two read-backs of one execution (its records, its count) hand over, whichever lands last
/// adding the row.
#[derive(Default)]
struct Halves {
    records: Option<Vec<u8>>,
    count: Option<u32>,
    left: u8,
}

/// An indirect dispatch of `program` was recorded on `list` (`crate::draw`, `CMAC_CUT_DIAG` on): its
/// records are `len` bytes of `args` from `at` (`stride` apart, at most `max`), its count, if the
/// title gives one, 4 bytes of `count` at its offset. Both are read back.
pub(crate) fn executed(
    list: &crate::host::HostList,
    program: u64,
    args: (&windows::Win32::Graphics::Direct3D12::ID3D12Resource, u64),
    (stride, max): (u32, u32),
    count: Option<(&windows::Win32::Graphics::Direct3D12::ID3D12Resource, u64)>,
) {
    let phase = super::phase().unwrap_or(255);
    let frame = crate::frame::current();
    let len = (u64::from(stride.max(12)) * u64::from(max.max(1))).min(MOST_RECORD_BYTES);
    let halves = Arc::new(Mutex::new(Halves { left: 1 + u8::from(count.is_some()), ..Halves::default() }));
    let finish = move |h: &mut Halves| {
        h.left = h.left.saturating_sub(1);
        if h.left > 0 {
            return;
        }
        let Some(bytes) = h.records.take() else { return };
        let records = h.count.unwrap_or(max).min(max);
        landed(frame, program, phase, groups(&bytes, stride, records));
    };
    let (h1, f1) = (halves.clone(), finish.clone());
    if !super::readback::copy(list, args.0, args.1, len, true, move |bytes| {
        let mut h = h1.lock().unwrap_or_else(|e| e.into_inner());
        h.records = Some(bytes.to_vec());
        f1(&mut h);
    }) {
        return;
    }
    if let Some((buffer, at)) = count {
        let h2 = halves.clone();
        let recorded = super::readback::copy(list, buffer, at, 4, false, move |bytes| {
            let mut h = h2.lock().unwrap_or_else(|e| e.into_inner());
            h.count = bytes.get(..4).map(|w| u32::from_le_bytes([w[0], w[1], w[2], w[3]]));
            finish(&mut h);
        });
        if !recorded {
            // (No count read back: the records' bound stands for it.)
            let mut h = halves.lock().unwrap_or_else(|e| e.into_inner());
            h.left = h.left.saturating_sub(1);
        }
    }
}

/// Sums by program over the frames kept up to `newest` (the window's rows: those not yet reported).
fn sums(frames: &VecDeque<(u64, HashMap<u64, Row>)>, from: u64) -> HashMap<u64, Sums> {
    let mut out: HashMap<u64, Sums> = HashMap::new();
    for (_, rows) in frames.iter().filter(|(f, _)| *f >= from) {
        for (p, r) in rows {
            let s = out.entry(*p).or_default();
            s.frames += 1;
            s.executions += r.executions;
            s.records += r.records;
            s.groups += r.groups;
            s.largest = s.largest.max(r.groups);
            s.max_x = s.max_x.max(r.max_x);
        }
    }
    for (_, rows) in frames.iter().filter(|(f, _)| *f >= from) {
        for (p, r) in rows {
            if let Some(s) = out.get_mut(p) {
                let mean = s.groups / s.frames.max(1);
                s.over += u64::from(r.groups > 2 * mean.max(1));
            }
        }
    }
    out
}

/// Where the last window ended (frames before are reported).
static REPORTED: Mutex<u64> = Mutex::new(0);

pub(crate) fn report(bb: bool) {
    let (rows, phase_of) = {
        let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
        let Some(s) = guard.as_mut() else { return };
        s.stretches = 0;
        let mut from = REPORTED.lock().unwrap_or_else(|e| e.into_inner());
        // (The newest frame may still be landing: it goes to the next window.)
        let newest = s.frames.back().map_or(0, |(f, _)| *f);
        let rows: VecDeque<(u64, HashMap<u64, Row>)> = s.frames.iter().filter(|(f, _)| *f >= *from && *f < newest).cloned().collect();
        *from = newest;
        (rows, s.phase_of.clone())
    };
    let sums = sums(&rows, 0);
    if sums.is_empty() {
        return;
    }
    let mut by: Vec<(u64, Sums)> = sums.into_iter().collect();
    by.sort_by_key(|(p, s)| (std::cmp::Reverse(s.groups / s.frames.max(1)), *p));
    let phase_frames = rows.len() as u64;
    let phase_groups: u64 = by.iter().filter(|(p, _)| phase_of.get(p) == Some(&PHASE)).map(|(_, s)| s.groups).sum();
    let mut line = format!(
        "cut diag groups (T8, P11-N1, CMAC_CUT_DIAG) over {phase_frames} frames read back: phase {PHASE} {:.0} groups a \
         frame; by program (frames, groups a frame mean / largest frame, records a frame, the largest x, frames over twice \
         the mean):",
        phase_groups as f64 / phase_frames.max(1) as f64
    );
    for (p, s) in &by {
        let f = s.frames.max(1) as f64;
        let _ = write!(
            line,
            " {p:016x} (phase {}) {} frames, {:.0} / {}, {:.1}, x {}, {} over;",
            phase_of.get(p).copied().unwrap_or(255),
            s.frames,
            s.groups as f64 / f,
            s.largest,
            s.records as f64 / f,
            s.max_x,
            s.over
        );
    }
    super::logged(line);
    if bb {
        for (p, s) in &by {
            crate::blackbox::note_cut_groups(
                u16::from(phase_of.get(p).copied().unwrap_or(255)),
                [*p, super::pack32(s.frames, s.groups / s.frames.max(1)), super::pack32(s.largest, u64::from(s.max_x)), super::pack32(s.over, s.records / s.frames.max(1))],
            );
        }
    }
}

/// The first 16-digit hexadecimal word in a mark's name: the program it names.
pub(crate) fn program_in(name: &str) -> Option<u64> {
    let b = name.as_bytes();
    let hex = |c: u8| c.is_ascii_hexdigit();
    let mut i = 0;
    while i + 16 <= b.len() {
        if (i == 0 || !hex(b[i - 1])) && b[i..i + 16].iter().all(|&c| hex(c)) && b.get(i + 16).is_none_or(|&c| !hex(c)) {
            return u64::from_str_radix(&name[i..i + 16], 16).ok();
        }
        i += 1;
    }
    None
}

/// `crate::cardzones` (`CMAC_CARD_TIMES` with `CMAC_CUT_DIAG`): a stretch of `ms` under the mark
/// `name` in `scope` landed on `queue`. One of [`STRETCH_MS`] or more that names a program is said
/// with that program's groups in the frames kept last.
pub(crate) fn stretch(queue: usize, scope: Option<&str>, name: &str, ms: f64) {
    if ms < STRETCH_MS {
        return;
    }
    let Some(program) = program_in(name) else { return };
    let now = crate::frame::current();
    let recent: Vec<(u64, Option<Row>)> = {
        let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
        let Some(s) = guard.as_mut() else { return };
        if s.stretches >= MOST_STRETCHES {
            return;
        }
        s.stretches += 1;
        s.frames.iter().rev().take(6).map(|(f, rows)| (*f, rows.get(&program).copied())).collect()
    };
    let mut line = format!(
        "cut diag stretch (T8, P11-N1, CMAC_CUT_DIAG): {} {name} {ms:.3} ms on queue {queue}, landed in frame {now}; {program:016x}'s groups in the frames read back last:",
        scope.unwrap_or("outside render phases")
    );
    for (f, row) in &recent {
        let _ = match row {
            Some(r) => write!(line, " {f}: {} ({} records, x {});", r.groups, r.records, r.max_x),
            None => write!(line, " {f}: none;"),
        };
    }
    super::logged(line);
    if mudskipper_blackbox::running() {
        let latest = recent.iter().find_map(|(_, r)| *r).unwrap_or_default();
        crate::blackbox::note_cut_stretch([program, (ms * 1000.0) as u64, latest.groups, now]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn records(r: &[[u32; 3]], stride: usize) -> Vec<u8> {
        let mut b = vec![0u8; r.len() * stride];
        for (i, xyz) in r.iter().enumerate() {
            for (k, v) in xyz.iter().enumerate() {
                b[i * stride + k * 4..i * stride + k * 4 + 4].copy_from_slice(&v.to_le_bytes());
            }
        }
        b
    }

    #[test]
    fn groups_are_summed_up_to_the_count() {
        let b = records(&[[4, 2, 1], [10, 1, 1], [7, 7, 7]], 16);
        assert_eq!(groups(&b, 16, 2), Row { executions: 1, records: 2, groups: 18, max_x: 10 });
        assert_eq!(groups(&b, 16, 9).records, 3, "no further than the bytes");
        assert_eq!(groups(&b, 16, 0).groups, 0);
        // A stride under 12 reads as 12.
        assert_eq!(groups(&records(&[[3, 1, 1]], 12), 4, 1).groups, 3);
    }

    #[test]
    fn programs_are_found_in_mark_names() {
        assert_eq!(program_in("CS 9c15f00bc28065f6"), Some(0x9c15_f00b_c280_65f6));
        assert_eq!(program_in("draws + VS 7affbd5bbaa830f3 + PS 6318f669e4f17d65"), Some(0x7aff_bd5b_baa8_30f3));
        assert_eq!(program_in("9c15f00bc28065f6a"), None, "17 digits are no program");
        assert_eq!(program_in("layer: depth textures and their twins"), None);
    }

    #[test]
    fn sums_count_frames_over_twice_the_mean() {
        let mut frames = VecDeque::new();
        for (f, g) in [(1u64, 10u64), (2, 10), (3, 10), (4, 50)] {
            let mut rows = HashMap::new();
            rows.insert(7u64, Row { executions: 1, records: 1, groups: g, max_x: g as u32 });
            frames.push_back((f, rows));
        }
        let s = sums(&frames, 0)[&7];
        assert_eq!((s.frames, s.groups, s.largest, s.max_x, s.over), (4, 80, 50, 50, 1));
        assert_eq!(sums(&frames, 4)[&7].frames, 1);
    }

    #[test]
    fn wanted_dispatches() {
        assert!(wanted(1, Some(PHASE)));
        assert!(wanted(WATCHED[0], None));
        assert!(!wanted(1, Some(15)));
    }
}
