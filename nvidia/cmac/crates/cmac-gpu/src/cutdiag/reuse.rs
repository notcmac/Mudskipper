//! G-K4 of the cut plan (`CMAC_CUT_DIAG`): would ray-tracing structure builds moved to a compute
//! queue race the title work around them? Per frame, the title memory the phase-78 build calls
//! read (vertices, indices, instance arrays: what `crate::rt` brings up to date for them), use as
//! scratch, and build into ([`built`]); the title memory the title's own work in phase 78 (the
//! skinning and the two dispatches after the builds) and in the watched phases ([`WATCHED`]: 74
//! to 82 and the wait-at-phase-1 variant's partners 23 to 26 and 40) reads and writes, as the
//! host's copies of title buffers are asked for it ([`touch`]: `crate::shadow`'s refreshes and
//! held uses are reads, its declared shader writes writes).
//!
//! Two frames later the frame's sets are met against one another ([`Frame::meet`]), by watched
//! phase:
//! - its writes against the builds' inputs (the builds would read memory it writes);
//! - its reads and writes against the builds' structures and scratch;
//! - its reads against what phase 78's title work wrote (the skinning output);
//! - its writes against what phase 78's title work read or wrote.
//!
//! What this cannot see (so every count is a lower bound): textures and render targets (only
//! buffers, through their host copies), binds the host skips as unchanged since the list last
//! asked, the fed heap's bytes (answered without a refresh), and title work of a written-down
//! list translated where no phase was said. The builds' host sizes stand for their structures'
//! ranges.

use std::cell::Cell;
use std::collections::VecDeque;
use std::sync::Mutex;

/// The phase the builds are in.
pub(crate) const BUILDS: u8 = 78;
/// The phases whose title work is met against the builds' (the plan's partners: 74, 79, 81, 82
/// and the shadows for the safe variant, 74 to 82 in all; 23 to 26 and 40 for the
/// wait-at-phase-1 variant).
pub(crate) const WATCHED: [u8; 13] = [23, 24, 25, 26, 40, 74, 75, 76, 77, 79, 80, 81, 82];
const N: usize = WATCHED.len();
/// Most ranges a set keeps a frame (past them: counted, not kept).
const MOST: usize = 1 << 16;
/// Frames kept before a frame is met (late translations of a frame's lists).
const BEHIND: u64 = 2;

/// A range of title addresses, `[start, end)`.
pub(crate) type Span = (u64, u64);

thread_local! {
    /// The layer's own build recording on this thread: its refreshes are the builds', not the title's.
    static IN_BUILD: Cell<bool> = const { Cell::new(false) };
}

/// While alive, this thread records the layer's ray-tracing builds ([`building`]).
pub(crate) struct Building(bool);

impl Drop for Building {
    fn drop(&mut self) {
        IN_BUILD.set(self.0);
    }
}

/// The layer records a call's builds on this thread from here until the guard drops.
pub(crate) fn building() -> Building {
    Building(IN_BUILD.replace(true))
}

/// Which of the watched phases `phase` is.
fn watched(phase: u8) -> Option<usize> {
    WATCHED.iter().position(|&p| p == phase)
}

#[derive(Default)]
struct Uses {
    read: Vec<Span>,
    write: Vec<Span>,
}

/// One frame's sets.
#[derive(Default)]
struct Frame {
    frame: u64,
    dest: Vec<Span>,
    scratch: Vec<Span>,
    inputs: Vec<Span>,
    /// Build calls in phase 78, and elsewhere (not met).
    calls: u64,
    calls_elsewhere: u64,
    /// Phase 78's title work.
    p78: Uses,
    watched: [Uses; N],
    /// Ranges not kept (a set full).
    capped: u64,
}

fn push(set: &mut Vec<Span>, span: Span, capped: &mut u64) {
    if span.1 <= span.0 {
        return;
    }
    if set.len() >= MOST {
        *capped += 1;
    } else {
        set.push(span);
    }
}

/// `set` sorted, with ranges that meet or touch made one.
pub(crate) fn merge(set: &mut Vec<Span>) {
    set.sort_unstable();
    let mut out: Vec<Span> = Vec::with_capacity(set.len());
    for &(a, b) in set.iter() {
        match out.last_mut() {
            Some(last) if a <= last.1 => last.1 = last.1.max(b),
            _ => out.push((a, b)),
        }
    }
    *set = out;
}

/// Of two merged sets: the bytes they share, and the first range of `a` that meets `b` with
/// the one it meets.
pub(crate) fn meet(a: &[Span], b: &[Span]) -> (u64, Option<(Span, Span)>) {
    let (mut i, mut j, mut bytes, mut first) = (0, 0, 0u64, None);
    while i < a.len() && j < b.len() {
        let (x, y) = (a[i], b[j]);
        let (lo, hi) = (x.0.max(y.0), x.1.min(y.1));
        if lo < hi {
            bytes += hi - lo;
            first.get_or_insert((x, y));
        }
        if x.1 <= y.1 {
            i += 1;
        } else {
            j += 1;
        }
    }
    (bytes, first)
}

/// The kinds of meeting, by watched phase.
const K_WRITES_INPUTS: usize = 0;
const K_TOUCHES_OUTPUTS: usize = 1;
const K_READS_SKIN: usize = 2;
const K_WRITES_SKIN_USE: usize = 3;
const KINDS: usize = 4;
const KIND_NAMES: [&str; KINDS] =
    ["its writes meet the builds' inputs", "it meets the builds' structures or scratch", "it reads what phase 78's title work wrote", "its writes meet what phase 78's title work used"];

/// What a frame's meeting found.
#[derive(Default, Debug, PartialEq)]
pub(crate) struct Met {
    /// By kind, by watched phase: bytes met.
    pub(crate) bytes: [[u64; N]; KINDS],
    /// Ranges each watched phase touched, and phase 78's title work.
    pub(crate) touches: [u64; N],
    pub(crate) touches_78: u64,
    /// The first meeting: kind, watched phase index, its range, the other.
    pub(crate) example: Option<(usize, usize, Span, Span)>,
}

impl Frame {
    fn meet(mut self) -> (Met, Frame) {
        for set in [&mut self.dest, &mut self.scratch, &mut self.inputs, &mut self.p78.read, &mut self.p78.write] {
            merge(set);
        }
        let mut outputs = self.dest.clone();
        outputs.extend_from_slice(&self.scratch);
        merge(&mut outputs);
        let mut p78_use = self.p78.read.clone();
        p78_use.extend_from_slice(&self.p78.write);
        merge(&mut p78_use);
        let mut met = Met { touches_78: (self.p78.read.len() + self.p78.write.len()) as u64, ..Met::default() };
        for (p, uses) in self.watched.iter_mut().enumerate() {
            met.touches[p] = (uses.read.len() + uses.write.len()) as u64;
            merge(&mut uses.read);
            merge(&mut uses.write);
            let mut any = uses.read.clone();
            any.extend_from_slice(&uses.write);
            merge(&mut any);
            let pairs: [(&[Span], &[Span]); KINDS] =
                [
                    (uses.write.as_slice(), self.inputs.as_slice()),
                    (any.as_slice(), outputs.as_slice()),
                    (uses.read.as_slice(), self.p78.write.as_slice()),
                    (uses.write.as_slice(), p78_use.as_slice()),
                ];
            for (k, (a, b)) in pairs.into_iter().enumerate() {
                let (bytes, first) = meet(a, b);
                met.bytes[k][p] = bytes;
                if let (None, Some((x, y))) = (met.example, first) {
                    met.example = Some((k, p, x, y));
                }
            }
        }
        (met, self)
    }
}

/// The window's sums.
#[derive(Default)]
struct Window {
    frames: u64,
    frames_with_builds: u64,
    calls: u64,
    calls_elsewhere: u64,
    /// By kind, by watched phase: frames that met.
    met: [[u64; N]; KINDS],
    /// By kind: frames that met in any watched phase.
    met_any: [u64; KINDS],
    bytes: [[u64; N]; KINDS],
    touches: [u64; N],
    touches_78: u64,
    capped: u64,
    example: Option<String>,
}

impl Window {
    fn add(&mut self, met: &Met, f: &Frame) {
        self.frames += 1;
        self.frames_with_builds += u64::from(f.calls > 0);
        self.calls += f.calls;
        self.calls_elsewhere += f.calls_elsewhere;
        self.capped += f.capped;
        self.touches_78 += met.touches_78;
        for p in 0..N {
            self.touches[p] += met.touches[p];
            for k in 0..KINDS {
                self.bytes[k][p] += met.bytes[k][p];
                self.met[k][p] += u64::from(met.bytes[k][p] > 0);
            }
        }
        for k in 0..KINDS {
            self.met_any[k] += u64::from(met.bytes[k].iter().any(|&b| b > 0));
        }
        if self.example.is_none()
            && let Some((k, p, x, y)) = met.example
        {
            self.example = Some(format!(
                "frame {}: phase {} {:#x}..{:#x}: {} {:#x}..{:#x}",
                f.frame, WATCHED[p], x.0, x.1, KIND_NAMES[k], y.0, y.1
            ));
        }
    }

    /// The bit of each watched phase that met by kind `k`.
    fn mask(&self, k: usize) -> u64 {
        (0..N).filter(|&p| self.met[k][p] > 0).fold(0, |m, p| m | 1 << p)
    }

    fn line(&self, frames: u64) -> String {
        let f = frames.max(1) as f64;
        let mut phases = Vec::new();
        let mut quiet = Vec::new();
        for p in 0..N {
            if self.touches[p] == 0 {
                quiet.push(WATCHED[p].to_string());
                continue;
            }
            let met: Vec<String> = (0..KINDS).map(|k| format!("{} ({} bytes)", self.met[k][p], self.bytes[k][p])).collect();
            phases.push(format!(
                "phase {} {:.1} ranges a frame, frames met: writes>inputs {}, any>structures/scratch {}, reads>78 writes {}, writes>78 uses {}",
                WATCHED[p],
                self.touches[p] as f64 / f,
                met[K_WRITES_INPUTS],
                met[K_TOUCHES_OUTPUTS],
                met[K_READS_SKIN],
                met[K_WRITES_SKIN_USE]
            ));
        }
        format!(
            "cut diag reuse (G-K4, CMAC_CUT_DIAG) over {} frames met ({} with phase-78 builds): build calls a frame {:.2} in \
             phase 78, {:.2} elsewhere (not met); phase 78 title work {:.1} ranges a frame; {}; no ranges seen in phases: {}; \
             ranges not kept {}; first meeting: {}",
            self.frames,
            self.frames_with_builds,
            self.calls as f64 / f,
            self.calls_elsewhere as f64 / f,
            self.touches_78 as f64 / f,
            if phases.is_empty() { "no watched phase seen".to_owned() } else { phases.join("; ") },
            if quiet.is_empty() { "none".to_owned() } else { quiet.join(",") },
            self.capped,
            self.example.as_deref().unwrap_or("none")
        )
    }

    /// The black box's `cut_reuse` (960): frames met, of them with builds, build calls ×10 in 78
    /// and elsewhere (16 bits each); the watched phases that met, a 16-bit mask by kind (bit i
    /// = `WATCHED[i]`); frames met by kind (any phase, 16 bits each); ranges touched ×10 a
    /// frame in the watched phases (high 32) and in phase 78's title work (low 32).
    fn event(&self, frames: u64) -> [u64; 4] {
        [
            super::pack16([self.frames, self.frames_with_builds, super::x10(self.calls, frames), super::x10(self.calls_elsewhere, frames)]),
            super::pack16([self.mask(0), self.mask(1), self.mask(2), self.mask(3)]),
            super::pack16(self.met_any),
            super::pack32(super::x10(self.touches.iter().sum(), frames), super::x10(self.touches_78, frames)),
        ]
    }
}

struct State {
    frames: VecDeque<Frame>,
    window: Window,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

/// The frame being recorded's sets (made where new), meeting frames left behind.
fn with_frame(f: impl FnOnce(&mut Frame)) {
    let now = crate::frame::current();
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let state = guard.get_or_insert_with(|| State { frames: VecDeque::new(), window: Window::default() });
    while state.frames.front().is_some_and(|fr| fr.frame + BEHIND < now) {
        let Some(old) = state.frames.pop_front() else { break };
        let (met, old) = old.meet();
        state.window.add(&met, &old);
    }
    let at = match state.frames.iter().position(|fr| fr.frame == now) {
        Some(at) => at,
        None => {
            state.frames.push_back(Frame { frame: now, ..Frame::default() });
            state.frames.len() - 1
        }
    };
    f(&mut state.frames[at]);
}

/// The title used `len` bytes of its memory at `address` (`write`: shaders may write them), seen
/// where the host's copy of the buffer is asked for (`crate::shadow`).
#[inline]
pub(crate) fn touch(address: u64, len: u64, write: bool) {
    if !super::on() {
        return;
    }
    touch_on(address, len, write);
}

#[cold]
fn touch_on(address: u64, len: u64, write: bool) {
    if IN_BUILD.get() {
        return;
    }
    let Some(phase) = super::phase() else { return };
    // (`None`: phase 78's title work.)
    let slot = if phase == BUILDS {
        None
    } else {
        match watched(phase) {
            Some(p) => Some(p),
            None => return,
        }
    };
    let span = (address, address.saturating_add(len));
    with_frame(|f| {
        let uses = match slot {
            None => &mut f.p78,
            Some(p) => &mut f.watched[p],
        };
        let set = if write { &mut uses.write } else { &mut uses.read };
        push(set, span, &mut f.capped);
    });
}

/// A title build call (`crate::rt`'s `built`): the structures it builds, the scratch it gives
/// them, and what the builds read, as title address ranges.
pub(crate) fn built(dest: &[Span], scratch: &[Span], inputs: &[Span]) {
    if !super::on() {
        return;
    }
    let in_78 = super::phase() == Some(BUILDS);
    with_frame(|f| {
        if !in_78 {
            f.calls_elsewhere += 1;
            return;
        }
        f.calls += 1;
        for (set, from) in [(&mut f.dest, dest), (&mut f.scratch, scratch), (&mut f.inputs, inputs)] {
            for &s in from {
                push(set, s, &mut f.capped);
            }
        }
    });
}

/// The report's window: the line, the black box's event.
pub(crate) fn report(frames: u64, bb: bool) {
    let window = {
        let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
        let Some(state) = guard.as_mut() else { return };
        std::mem::take(&mut state.window)
    };
    if window.frames == 0 {
        return;
    }
    super::logged(window.line(frames));
    if bb {
        crate::blackbox::note_cut_reuse(window.event(frames));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_merge_and_meet() {
        let mut a = vec![(30, 40), (0, 10), (5, 12), (12, 14)];
        merge(&mut a);
        assert_eq!(a, vec![(0, 14), (30, 40)]);
        let b = vec![(13, 31), (50, 60)];
        let (bytes, first) = meet(&a, &b);
        assert_eq!(bytes, 2);
        assert_eq!(first, Some(((0, 14), (13, 31))));
        assert_eq!(meet(&a, &[(14, 30)]).0, 0, "ends are open");
        assert_eq!(meet(&[], &b), (0, None));
    }

    #[test]
    fn a_frame_meets_by_kind_and_phase() {
        let mut f = Frame { frame: 9, calls: 1, ..Frame::default() };
        f.inputs = vec![(0x1000, 0x2000)];
        f.dest = vec![(0x8000, 0x9000)];
        f.scratch = vec![(0xA000, 0xB000)];
        f.p78.write = vec![(0x1000, 0x1800)];
        let p79 = watched(79).unwrap();
        let p74 = watched(74).unwrap();
        // Phase 79 writes some of the builds' inputs and reads the skinning output.
        f.watched[p79].write = vec![(0x1F00, 0x2100)];
        f.watched[p79].read = vec![(0x1000, 0x1010)];
        // Phase 74 reads into the scratch.
        f.watched[p74].read = vec![(0xAFF0, 0xC000)];
        let (met, f) = f.meet();
        assert_eq!(met.bytes[K_WRITES_INPUTS][p79], 0x100);
        assert_eq!(met.bytes[K_READS_SKIN][p79], 0x10);
        assert_eq!(met.bytes[K_WRITES_SKIN_USE][p79], 0);
        assert_eq!(met.bytes[K_TOUCHES_OUTPUTS][p74], 0x10);
        assert_eq!(met.bytes[K_WRITES_INPUTS][p74], 0);
        assert_eq!(met.touches[p79], 2);
        assert_eq!(met.touches_78, 1);
        let mut w = Window::default();
        w.add(&met, &f);
        assert_eq!(w.mask(K_WRITES_INPUTS), 1 << p79);
        assert_eq!(w.mask(K_TOUCHES_OUTPUTS), 1 << p74);
        let line = w.line(1);
        assert!(line.contains("phase 79 2.0 ranges a frame, frames met: writes>inputs 1 (256 bytes)"), "{line}");
        assert!(line.contains("no ranges seen in phases: 23,24,25,26,40,75,76,77,80,81,82"), "{line}");
        let e = w.event(1);
        assert_eq!(e[0] >> 48, 1);
        assert_eq!((e[1] >> 48) & 0xFFFF, 1 << p79);
        assert_eq!(e[2] >> 48, 1, "one frame met by writes over inputs");
    }

    #[test]
    fn full_sets_count_what_they_drop() {
        let mut set = Vec::new();
        let mut capped = 0;
        for i in 0..(MOST as u64 + 3) {
            push(&mut set, (i * 2, i * 2 + 1), &mut capped);
        }
        push(&mut set, (5, 5), &mut capped);
        assert_eq!(set.len(), MOST);
        assert_eq!(capped, 3);
    }

    #[test]
    fn the_watched_phases_leave_out_the_builds() {
        assert!(watched(BUILDS).is_none());
        assert_eq!(watched(82), Some(N - 1));
        assert!(N <= 16, "a 16-bit mask holds them");
    }
}
