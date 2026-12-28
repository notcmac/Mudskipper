//! PO-K3 of the cut plan (`CMAC_CUT_DIAG`): is the ACES LUT bake (compute program
//! c381deaed1adb29e, one dispatch a frame) run again on the same inputs? At each dispatch of a
//! watched program ([`WATCHED`]) its compute root arguments as the title set them
//! (`crate::draw`'s dispatch): root constants; root views with the first [`VIEW_BYTES`] bytes of
//! title memory there (its constants as the CPU wrote them); descriptor tables with the first
//! [`TABLE_BYTES`] bytes at their address (the descriptors, which name the destination's memory),
//! and its group counts. A checksum of all of it says whether the dispatch had the inputs of the
//! one before.
//!
//! Each window a line per program seen (`cut diag bake`): dispatches and frames, those with the
//! inputs of the one before, the distinct inputs; the first time and at each change (at most
//! [`MOST_DUMPS`] a window) a line with the inputs in hex. The black box's `cut_bake` (965).
//!
//! What this cannot see: what the card writes into the inputs' memory (title memory is read as the
//! CPU sees it), and whether another command writes the destination between two bakes.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::Mutex;

/// The programs watched: the ACES LUT bake.
pub(crate) const WATCHED: [u64; 1] = [0xc381_deae_d1ad_b29e];
/// Bytes read at a root view, and at a table.
pub(crate) const VIEW_BYTES: usize = 256;
pub(crate) const TABLE_BYTES: usize = 128;
/// Most input dumps a window.
const MOST_DUMPS: u64 = 8;

/// A root argument of a watched dispatch.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Input {
    None,
    Words(Vec<u32>),
    /// A root view: its title address and the bytes there (`None`: not readable).
    View(u64, Option<Vec<u8>>),
    /// A descriptor table: its address and the bytes there.
    Table(u64, Option<Vec<u8>>),
}

/// Whether dispatches of `program` are watched.
pub(crate) fn watched(program: u64) -> bool {
    WATCHED.contains(&program)
}

/// Reads `n` bytes of title memory at `address` (`None` where not readable).
pub(crate) fn title_bytes(address: u64, n: usize) -> Option<Vec<u8>> {
    let mut bytes = vec![0u8; n];
    (address != 0 && crate::host::read_title(address as *const u8, &mut bytes)).then_some(bytes)
}

fn sum(inputs: &[Input], groups: [u32; 3]) -> u64 {
    let mut bytes: Vec<u8> = Vec::new();
    for g in groups {
        bytes.extend_from_slice(&g.to_le_bytes());
    }
    for i in inputs {
        match i {
            Input::None => bytes.push(0),
            Input::Words(w) => {
                bytes.push(1);
                w.iter().for_each(|w| bytes.extend_from_slice(&w.to_le_bytes()));
            }
            Input::View(a, b) | Input::Table(a, b) => {
                bytes.push(if matches!(i, Input::View(..)) { 2 } else { 3 });
                bytes.extend_from_slice(&a.to_le_bytes());
                bytes.extend_from_slice(b.as_deref().unwrap_or(&[0xFF; 1]));
            }
        }
    }
    super::readback::checksum(&bytes)
}

fn dump(program: u64, inputs: &[Input], groups: [u32; 3], why: &str) -> String {
    let hex = |b: &Option<Vec<u8>>| match b {
        None => "unreadable".to_owned(),
        Some(b) => b.chunks(4).map(|w| w.iter().rev().fold(String::new(), |mut s, x| {
            let _ = write!(s, "{x:02x}");
            s
        })).collect::<Vec<_>>().join(" "),
    };
    let mut s = format!("cut diag bake (PO-K3, CMAC_CUT_DIAG) {program:016x} inputs ({why}): groups {}x{}x{}", groups[0], groups[1], groups[2]);
    for (p, i) in inputs.iter().enumerate() {
        let _ = match i {
            Input::None => write!(s, "; root {p} none"),
            Input::Words(w) => write!(s, "; root {p} constants {}", w.iter().map(|w| format!("{w:08x}")).collect::<Vec<_>>().join(" ")),
            Input::View(a, b) => write!(s, "; root {p} view {a:#x}: {}", hex(b)),
            Input::Table(a, b) => write!(s, "; root {p} table {a:#x}: {}", hex(b)),
        };
    }
    s
}

#[derive(Default)]
struct Program {
    dispatches: u64,
    frames: u64,
    last_frame: u64,
    same: u64,
    last: Option<u64>,
    distinct: Vec<u64>,
    dumps: u64,
}

impl Program {
    /// A dispatch with inputs `sum` in frame `frame`: whether its inputs are dumped (first seen,
    /// or changed, while dumps are left this window).
    fn add(&mut self, sum: u64, frame: u64) -> Option<&'static str> {
        self.dispatches += 1;
        if self.last_frame != frame || self.frames == 0 {
            self.frames += 1;
            self.last_frame = frame;
        }
        let why = match self.last {
            Some(l) if l == sum => {
                self.same += 1;
                None
            }
            Some(_) => Some("changed"),
            None => Some("first"),
        };
        self.last = Some(sum);
        if !self.distinct.contains(&sum) && self.distinct.len() < 1024 {
            self.distinct.push(sum);
        }
        let dumped = why.filter(|_| self.dumps < MOST_DUMPS);
        self.dumps += u64::from(dumped.is_some());
        dumped
    }

    fn line(&self, program: u64, frames: u64) -> String {
        format!(
            "cut diag bake (PO-K3, CMAC_CUT_DIAG) {program:016x} over {frames} frames: {} dispatches in {} frames, {} with \
             the inputs of the dispatch before, {} distinct inputs",
            self.dispatches,
            self.frames,
            self.same,
            self.distinct.len()
        )
    }

    /// The black box's `cut_bake` (965): the program; dispatches (high 32) and frames with one
    /// (low 32); those with the inputs of the one before (high 32) and distinct inputs (low 32);
    /// the last inputs' checksum.
    fn event(&self, program: u64) -> [u64; 4] {
        use super::pack32;
        [
            program,
            pack32(self.dispatches, self.frames),
            pack32(self.same, self.distinct.len() as u64),
            self.last.unwrap_or(0),
        ]
    }
}

static PROGRAMS: Mutex<Option<HashMap<u64, Program>>> = Mutex::new(None);

/// A dispatch of watched `program` (`crate::draw`, `CMAC_CUT_DIAG` on) with its root arguments
/// `inputs` and group counts.
pub(crate) fn dispatched(program: u64, inputs: &[Input], groups: [u32; 3]) {
    let s = sum(inputs, groups);
    let why = {
        let mut guard = PROGRAMS.lock().unwrap_or_else(|e| e.into_inner());
        guard.get_or_insert_with(HashMap::new).entry(program).or_default().add(s, crate::frame::current())
    };
    if let Some(why) = why {
        super::logged(dump(program, inputs, groups, why));
    }
}

pub(crate) fn report(frames: u64, bb: bool) {
    let programs: Vec<(u64, Program)> = {
        let mut guard = PROGRAMS.lock().unwrap_or_else(|e| e.into_inner());
        let Some(m) = guard.as_mut() else { return };
        m.iter_mut()
            .map(|(p, s)| {
                // (The inputs before stay, so the next window's first dispatch compares with them.)
                let keep = Program { last: s.last, ..Program::default() };
                (*p, std::mem::replace(s, keep))
            })
            .filter(|(_, s)| s.dispatches > 0)
            .collect()
    };
    for (program, s) in programs {
        super::logged(s.line(program, frames));
        if bb {
            crate::blackbox::note_cut_bake(s.event(program));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_inputs_are_told_from_changed_ones() {
        let a = [Input::Words(vec![1, 2]), Input::View(0x1000, Some(vec![1, 2, 3, 4])), Input::Table(0x2000, None)];
        let mut b = a.clone();
        assert_eq!(sum(&a, [4, 4, 64]), sum(&b, [4, 4, 64]));
        assert_ne!(sum(&a, [4, 4, 64]), sum(&a, [4, 4, 63]));
        b[1] = Input::View(0x1000, Some(vec![1, 2, 3, 5]));
        assert_ne!(sum(&a, [4, 4, 64]), sum(&b, [4, 4, 64]));
        let mut p = Program::default();
        assert_eq!(p.add(1, 10), Some("first"));
        assert_eq!(p.add(1, 11), None);
        assert_eq!(p.add(2, 12), Some("changed"));
        assert_eq!(p.add(2, 12), None);
        assert_eq!((p.dispatches, p.frames, p.same, p.distinct.len()), (4, 3, 2, 2));
        let l = p.line(WATCHED[0], 3);
        assert!(l.contains("c381deaed1adb29e over 3 frames: 4 dispatches in 3 frames, 2 with the inputs"), "{l}");
        assert_eq!(p.event(WATCHED[0])[2], (2 << 32) | 2);
    }

    #[test]
    fn dumps_are_hex_words_and_bounded() {
        let d = dump(WATCHED[0], &[Input::View(0x10, Some(vec![0x78, 0x56, 0x34, 0x12])), Input::None], [1, 2, 3], "first");
        assert!(d.ends_with("groups 1x2x3; root 0 view 0x10: 12345678; root 1 none"), "{d}");
        let mut p = Program::default();
        let dumped = (0..20).filter(|i| p.add(*i, *i).is_some()).count() as u64;
        assert_eq!(dumped, MOST_DUMPS);
    }
}
