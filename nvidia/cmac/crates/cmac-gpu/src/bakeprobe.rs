//! PO-K3 of the cut plan (2026-12-25), a measurement: `CMAC_AMD_BAKE_PROBE=1`. Does the ACES LUT
//! bake (compute program c381deaed1adb29e, one dispatch a frame) run again on exactly the bytes it
//! read the time before, or two times before? AMD cards alone (vendor 0x1002): on any other card the
//! switch is off whatever its value, and nothing here runs. Counters and log lines only: nothing
//! here changes what the card draws. With the switch off each hook costs one byte load ([`on`]).
//!
//! **What the bake reads** [read in the program, `cmac shader-info --disasm` of the console code
//! and the AMD translation's DXIL]. One table, root parameter 1 (user data dword 5), three entries:
//! - entry 0 (dword 0): a structured buffer view (t72, 376-byte elements), read by scalar loads at
//!   fixed offsets (bytes 80-111 and 196-367) and by vector loads at offsets the code computes from
//!   those bytes and the texel's place (a curve segment's index); every read is bounds-checked
//!   against the view, so the bytes it can read are the view's bytes, all of them, and its size;
//! - entry 1 (dword 8): the destination, a 3D unordered access view (u6), written by one
//!   `image_store` per thread and never read;
//! - entry 2 (dword 16): a constant view (b5), 48 bytes read at fixed offsets (0-3 and 16-47; the
//!   translation's `constant_reads` says `1:16:48:0`).
//!
//! Nothing else: no texture read, no sampler, no root constant beyond the table's address, no other
//! user data. The thread's output is a function of the group counts, the texel's place and those
//! bytes alone, so two bakes with the same read bytes (and view size where every byte is read)
//! write the same texels. The old counter (`crate::cutdiag::bake`) compared the root arguments and
//! the descriptors themselves, whose addresses move every frame (the views lie in per-frame memory);
//! this one follows the descriptors to the bytes they name and compares those.
//!
//! **What it takes at each bake** (`crate::draw`'s dispatch, after the bind), from the program's own
//! list of the entries it uses (`Translated::used`), so the reads are the program's whatever the
//! hash:
//! - a buffer view read only at fixed offsets (the translation's `constant_reads` with no computed
//!   read): its bytes up to the end of those reads ([`Part::Read`]);
//! - any other buffer view: its size and all its bytes, up to [`MOST_BYTES`];
//! - an unordered access view of a texture: the destination: the record's bytes in the title's heap
//!   and the host texture it names ([`Part::Dest`]); not a read;
//! - root constants: their words; and the group counts;
//! - anything it cannot follow: a reason bit ([`Part::Unknown`], [`NO_VIEW`] and on), and the bake is
//!   counted as not provable.
//!
//! Compared byte for byte (not by checksum) with the bake before and the one before that: the read
//! bytes, the destination, and both with no reason bit. Also: the writes of the destination's host
//! texture between two bakes that `HostList::uses` sees (copies, clears, unordered access through a
//! walked view; the bake's own bind is one of them, so 1 is the clean case), and whether that host
//! texture is in the alias pool.
//!
//! What it cannot see [read in code]: bytes are read from title memory as the CPU holds them when
//! the dispatch is recorded, not when the card runs it (a write after the recording, or by the card,
//! is not seen; ranges the layer knows the card alone writes are a reason bit, [`CARDS_OWN`]); the
//! destination's writers by render target, resolve or the card's own paths outside `uses`; lists
//! recorded on other threads in an order recording does not know. So "the same bytes" here is what
//! a skip would need, not yet what makes one safe.
//!
//! Each report (about 5 s): one `bake probe` line per program seen; the first bake and the first
//! changes of a window (at most [`MOST_DUMPS`]) a line with each part's size and checksum. Black box:
//! `amd_bake_probe` (994) each window, meta `amd_bake_probe` once.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, AtomicU64, AtomicUsize, Ordering::Relaxed};

/// The switch.
pub(crate) const SWITCH: &str = "CMAC_AMD_BAKE_PROBE";
/// The programs watched: the ACES LUT bake.
pub(crate) const WATCHED: [u64; 1] = [0xc381_deae_d1ad_b29e];
/// Most bytes taken of a view read whole; a larger one is [`TOO_BIG`].
pub(crate) const MOST_BYTES: u64 = 64 * 1024;
/// Most part lines a window.
const MOST_DUMPS: u64 = 6;

/// Reasons a bake is not provable (bits of [`Part::Unknown`]).
/// The record at an entry the program reads names no view.
pub(crate) const NO_VIEW: u32 = 1;
/// A view read whole is over [`MOST_BYTES`].
pub(crate) const TOO_BIG: u32 = 2;
/// The bytes meet a range the card alone writes (`crate::heapfeed::touches_cards_own`).
pub(crate) const CARDS_OWN: u32 = 4;
/// A view read at fixed offsets is shorter than those reads.
pub(crate) const SHORT_VIEW: u32 = 8;
/// An entry read that is no buffer (a texture, a sampler, another kind).
pub(crate) const OTHER_KIND: u32 = 16;
/// A root view the program uses (its range is not known).
pub(crate) const ROOT_VIEW: u32 = 32;
/// Title memory not readable.
pub(crate) const UNREADABLE: u32 = 64;
/// An unordered access view of a buffer (it may be read and written).
pub(crate) const UAV_BUFFER: u32 = 128;
/// The program can store to buffer memory or by address (more output than the destination).
pub(crate) const STORES: u32 = 256;

/// What the probe takes of one root argument or entry of a bake.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Part {
    /// Read bytes: the view's size where every byte of it is read (`None`: fixed reads alone), and
    /// the bytes.
    Read(Option<u64>, Vec<u8>),
    /// Root constants or the group counts.
    Words(Vec<u32>),
    /// The destination: the record's bytes, the host texture (0: not made or not known), whether
    /// that texture is in the alias pool.
    Dest(Vec<u8>, usize, bool),
    /// Not followed: reason bits.
    Unknown(u32),
}

impl Part {
    fn bytes(&self, out: &mut Vec<u8>) {
        match self {
            Part::Read(size, b) => {
                out.push(1);
                out.extend_from_slice(&size.unwrap_or(u64::MAX).to_le_bytes());
                out.extend_from_slice(&(b.len() as u64).to_le_bytes());
                out.extend_from_slice(b);
            }
            Part::Words(w) => {
                out.push(2);
                out.extend_from_slice(&(w.len() as u64).to_le_bytes());
                w.iter().for_each(|w| out.extend_from_slice(&w.to_le_bytes()));
            }
            Part::Dest(r, t, pooled) => {
                out.push(3);
                out.extend_from_slice(&(r.len() as u64).to_le_bytes());
                out.extend_from_slice(r);
                out.extend_from_slice(&(*t as u64).to_le_bytes());
                out.push(u8::from(*pooled));
            }
            Part::Unknown(why) => {
                out.push(4);
                out.extend_from_slice(&why.to_le_bytes());
            }
        }
    }

    fn short(&self) -> String {
        match self {
            Part::Read(size, b) => format!(
                "read {}{} B sum {:016x}",
                size.map_or(String::new(), |s| format!("whole view of {s} B, ")),
                b.len(),
                crate::cutdiag::readback::checksum(b)
            ),
            Part::Words(w) => format!("words {}", w.iter().map(|w| format!("{w:08x}")).collect::<Vec<_>>().join(" ")),
            Part::Dest(r, t, pooled) => format!(
                "destination record {} host texture {t:#x}{}",
                r.chunks(4)
                    .map(|w| w.iter().rev().fold(String::new(), |mut s, x| {
                        let _ = write!(s, "{x:02x}");
                        s
                    }))
                    .collect::<Vec<_>>()
                    .join(" "),
                if *pooled { " (alias pool)" } else { "" }
            ),
            Part::Unknown(why) => format!("not followed {why:#x}"),
        }
    }
}

/// Whether the probe is on: `CMAC_AMD_BAKE_PROBE` on an AMD card, one byte once known (1 off, 2 on).
#[inline(always)]
pub(crate) fn on() -> bool {
    static STATE: AtomicU8 = AtomicU8::new(0);
    match STATE.load(Relaxed) {
        0 => on_init(&STATE),
        state => state == 2,
    }
}

#[cold]
#[inline(never)]
fn on_init(state: &AtomicU8) -> bool {
    let asked = cmac_core::switch::on(SWITCH);
    let on = parse(asked, asked && crate::hwinfo::amd_card());
    state.store(1 + u8::from(on), Relaxed);
    let said = if on {
        tracing::info!(
            "bake probe: on ({SWITCH}, cut plan PO-K3; counters and logs only): the bytes the ACES LUT bake \
             c381deaed1adb29e reads, compared with the bakes one and two before"
        );
        "on (c381deaed1adb29e; counters only)"
    } else if asked {
        tracing::info!("bake probe: {SWITCH} is for AMD cards alone; off on this card");
        "off (not an AMD card)"
    } else {
        "off"
    };
    if mudskipper_blackbox::running() {
        mudskipper_blackbox::set_meta("amd_bake_probe", said);
    }
    on
}

/// The switch's value (`asked`) on a card (`amd`): off on any other card's.
fn parse(asked: bool, amd: bool) -> bool {
    asked && amd
}

/// Whether dispatches of `program` are watched.
pub(crate) fn watched(program: u64) -> bool {
    WATCHED.contains(&program)
}

/// The host texture the last bake wrote (0: none yet), and the writes of it seen since.
static DEST: AtomicUsize = AtomicUsize::new(0);
static WRITES: AtomicU64 = AtomicU64::new(0);

/// `HostList::uses` with a state that writes host texture `texture`: counted if it is the last
/// bake's destination. One byte load with the probe off.
#[inline]
pub(crate) fn written(texture: usize) {
    if on() && texture != 0 && DEST.load(Relaxed) == texture {
        WRITES.fetch_add(1, Relaxed);
    }
}

/// One bake's parts, split: the reads (with their reason bits) and the destination.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Taken {
    reads: Vec<Vec<u8>>,
    dest: Vec<u8>,
    why: u32,
}

fn take(parts: &[Part]) -> Taken {
    let mut t = Taken::default();
    for p in parts {
        match p {
            Part::Dest(..) => {
                p.bytes(&mut t.dest);
                // (An empty read in its place, so read parts keep the parts' numbers.)
                t.reads.push(Vec::new());
            }
            Part::Unknown(why) => {
                t.why |= why;
                let mut b = Vec::new();
                p.bytes(&mut b);
                t.reads.push(b);
            }
            _ => {
                let mut b = Vec::new();
                p.bytes(&mut b);
                t.reads.push(b);
            }
        }
    }
    t
}

/// What one bake is against the one before (`one`) and the one before that (`two`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Met {
    reads1: bool,
    reads2: bool,
    dest1: bool,
    dest2: bool,
    /// Bits of the read parts that differ from the bake before (part index; 63 for any past).
    changed: u64,
}

fn meet(now: &Taken, one: Option<&Taken>, two: Option<&Taken>) -> Met {
    let mut m = Met::default();
    if let Some(one) = one {
        m.reads1 = now.reads == one.reads;
        m.dest1 = now.dest == one.dest;
        let n = now.reads.len().max(one.reads.len());
        for i in 0..n {
            if now.reads.get(i) != one.reads.get(i) {
                m.changed |= 1 << i.min(63);
            }
        }
    }
    if let Some(two) = two {
        m.reads2 = now.reads == two.reads;
        m.dest2 = now.dest == two.dest;
    }
    m
}

#[derive(Default)]
struct Program {
    dispatches: u64,
    frames: u64,
    last_frame: u64,
    reads1: u64,
    reads2: u64,
    dest1: u64,
    dest2: u64,
    all1: u64,
    all2: u64,
    unprovable: u64,
    why: u32,
    changed: u64,
    /// Destination writes seen between two bakes: none, exactly one (the bake's own bind), more.
    writes: [u64; 3],
    pooled: u64,
    dumps: u64,
    /// The bakes one and two before (kept across windows).
    one: Option<Taken>,
    two: Option<Taken>,
}

impl Program {
    /// A bake with `parts` in frame `frame`, `writes` destination writes since the bake before
    /// (`None`: the first, or another destination): whether its parts are dumped, and why.
    fn add(&mut self, parts: &[Part], frame: u64, writes: Option<u64>) -> Option<&'static str> {
        self.dispatches += 1;
        if self.last_frame != frame || self.frames == 0 {
            self.frames += 1;
            self.last_frame = frame;
        }
        let now = take(parts);
        let m = meet(&now, self.one.as_ref(), self.two.as_ref());
        let provable = now.why == 0;
        self.reads1 += u64::from(m.reads1);
        self.reads2 += u64::from(m.reads2);
        self.dest1 += u64::from(m.dest1);
        self.dest2 += u64::from(m.dest2);
        self.all1 += u64::from(provable && m.reads1 && m.dest1);
        self.all2 += u64::from(provable && m.reads2 && m.dest2);
        self.unprovable += u64::from(!provable);
        self.why |= now.why;
        self.changed |= m.changed;
        if let Some(w) = writes {
            self.writes[w.min(2) as usize] += 1;
        }
        self.pooled += u64::from(parts.iter().any(|p| matches!(p, Part::Dest(_, _, true))));
        let why = match &self.one {
            None => Some("first"),
            Some(_) if !m.reads1 || !m.dest1 => Some("changed"),
            Some(_) => None,
        };
        self.two = self.one.replace(now);
        let dumped = why.filter(|_| self.dumps < MOST_DUMPS);
        self.dumps += u64::from(dumped.is_some());
        dumped
    }

    fn line(&self, program: u64, frames: u64) -> String {
        format!(
            "bake probe (PO-K3, {SWITCH}) {program:016x} over {frames} frames: {} bakes in {} frames; the bytes read \
             as the bake before {}, as two before {}; the destination as the bake before {}, two before {}; both and \
             provable as the bake before {}, two before {}; not provable {} (reasons {:#x}); read parts changed \
             against the bake before {:#x}; destination writes between bakes none {}, one {}, more {}; destination \
             in the alias pool {}",
            self.dispatches,
            self.frames,
            self.reads1,
            self.reads2,
            self.dest1,
            self.dest2,
            self.all1,
            self.all2,
            self.unprovable,
            self.why,
            self.changed,
            self.writes[0],
            self.writes[1],
            self.writes[2],
            self.pooled
        )
    }

    /// The black box's `amd_bake_probe` (994; `aux` the reason bits, low 16): the program; bakes
    /// (high 32) and frames with one (low 32); the bytes read as the bake before, as two before,
    /// both and provable as the bake before, as two before (16 bits each, highest first); not
    /// provable, the destination as the bake before, destination writes between bakes exactly one,
    /// other than one (16 bits each).
    fn event(&self, program: u64) -> [u64; 4] {
        use crate::cutdiag::{pack16, pack32};
        [
            program,
            pack32(self.dispatches, self.frames),
            pack16([self.reads1, self.reads2, self.all1, self.all2]),
            pack16([self.unprovable, self.dest1, self.writes[1], self.writes[0] + self.writes[2]]),
        ]
    }

    /// The window's counts back to zero, the bakes before kept.
    fn next_window(&mut self) -> Program {
        let keep = Program { one: self.one.take(), two: self.two.take(), last_frame: self.last_frame, ..Program::default() };
        std::mem::replace(self, keep)
    }
}

fn dump(program: u64, parts: &[Part], writes: Option<u64>, why: &str) -> String {
    let mut s = format!("bake probe (PO-K3, {SWITCH}) {program:016x} parts ({why}");
    if let Some(w) = writes {
        let _ = write!(s, ", {w} destination writes since the bake before");
    }
    s.push(')');
    for (i, p) in parts.iter().enumerate() {
        let _ = write!(s, "; {i}: {}", p.short());
    }
    s
}

static PROGRAMS: Mutex<Option<HashMap<u64, Program>>> = Mutex::new(None);

/// A bake of watched `program` (`crate::draw`, the probe on) with what it reads and writes,
/// `parts`; `dest` the destination's host texture (0: none known).
pub(crate) fn baked(program: u64, parts: &[Part], dest: usize) {
    let writes = WRITES.swap(0, Relaxed);
    let before = DEST.swap(dest, Relaxed);
    let writes = (before != 0 && before == dest).then_some(writes);
    let why = {
        let mut guard = PROGRAMS.lock().unwrap_or_else(|e| e.into_inner());
        guard.get_or_insert_with(HashMap::new).entry(program).or_default().add(parts, crate::frame::current(), writes)
    };
    if let Some(why) = why {
        tracing::info!("{}", dump(program, parts, writes, why));
    }
}

/// Frames presented since the last report.
static FRAMES: AtomicU64 = AtomicU64::new(0);

/// A frame is presented (with the probe on).
pub(crate) fn frame() {
    if on() {
        FRAMES.fetch_add(1, Relaxed);
    }
}

/// Each report (about 5 s, `crate::host`): the window's lines and black-box events.
pub(crate) fn report() {
    if !on() {
        return;
    }
    let frames = FRAMES.swap(0, Relaxed);
    let programs: Vec<(u64, Program)> = {
        let mut guard = PROGRAMS.lock().unwrap_or_else(|e| e.into_inner());
        let Some(m) = guard.as_mut() else { return };
        m.iter_mut().map(|(p, s)| (*p, s.next_window())).filter(|(_, s)| s.dispatches > 0).collect()
    };
    let bb = mudskipper_blackbox::running();
    for (program, s) in programs {
        tracing::info!("{}", s.line(program, frames));
        if bb {
            crate::blackbox::note_amd_bake_probe((s.why & 0xFFFF) as u16, s.event(program));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bake(constants: &[u8], table: &[u8], dest: usize) -> Vec<Part> {
        vec![
            Part::Words(vec![4, 4, 64]),
            Part::Read(Some(table.len() as u64), table.to_vec()),
            Part::Dest(vec![1, 2, 3, 4], dest, false),
            Part::Read(None, constants.to_vec()),
        ]
    }

    #[test]
    fn off_on_another_card() {
        assert!(!parse(true, false));
        assert!(!parse(false, true));
        assert!(parse(true, true));
    }

    #[test]
    fn the_same_bytes_are_told_from_one_and_two_bakes_back() {
        let mut p = Program::default();
        assert_eq!(p.add(&bake(&[1; 48], &[7; 376], 0x10), 1, None), Some("first"));
        // The same bytes at other addresses are the same bake: addresses are not compared.
        assert_eq!(p.add(&bake(&[1; 48], &[7; 376], 0x10), 2, Some(1)), None);
        // Alternating constants: the fourth equals two before, not one before.
        assert_eq!(p.add(&bake(&[2; 48], &[7; 376], 0x10), 3, Some(1)), Some("changed"));
        assert_eq!(p.add(&bake(&[1; 48], &[7; 376], 0x10), 4, Some(1)), Some("changed"));
        assert_eq!((p.dispatches, p.frames), (4, 4));
        assert_eq!((p.reads1, p.reads2), (1, 1));
        assert_eq!((p.all1, p.all2), (1, 1));
        assert_eq!((p.dest1, p.dest2), (3, 2));
        // Part 3 (the constants) changed, nothing else.
        assert_eq!(p.changed, 1 << 3);
        assert_eq!(p.writes, [0, 3, 0]);
        let line = p.line(WATCHED[0], 4);
        assert!(line.contains("c381deaed1adb29e over 4 frames: 4 bakes in 4 frames; the bytes read as the bake before 1, as two before 1"), "{line}");
        let e = p.event(WATCHED[0]);
        assert_eq!(e[1], (4 << 32) | 4);
        assert_eq!(e[2], (1 << 48) | (1 << 32) | (1 << 16) | 1);
        assert_eq!(e[3], (3 << 32) | (3 << 16));
    }

    #[test]
    fn a_view_size_or_a_destination_change_is_a_change() {
        let mut p = Program::default();
        p.add(&bake(&[1; 48], &[7; 376], 0x10), 1, None);
        // The whole-view read's size is part of what is compared.
        let mut grown = bake(&[1; 48], &[7; 376], 0x10);
        grown[1] = Part::Read(Some(752), vec![7; 376]);
        assert_eq!(p.add(&grown, 2, Some(1)), Some("changed"));
        // Another host texture is another destination, the reads the same.
        assert_eq!(p.add(&grown, 3, Some(1)), None);
        let mut moved = grown.clone();
        moved[2] = Part::Dest(vec![1, 2, 3, 4], 0x20, false);
        assert_eq!(p.add(&moved, 4, None), Some("changed"));
        assert_eq!((p.reads1, p.dest1, p.all1), (2, 2, 1));
    }

    #[test]
    fn a_part_not_followed_is_never_provable() {
        let mut p = Program::default();
        let parts = [Part::Words(vec![1]), Part::Unknown(TOO_BIG), Part::Dest(vec![], 1, true)];
        p.add(&parts, 1, None);
        p.add(&parts, 2, Some(2));
        assert_eq!((p.reads1, p.dest1, p.all1, p.unprovable, p.why), (1, 1, 0, 2, TOO_BIG));
        assert_eq!((p.writes, p.pooled), ([0, 0, 1], 2));
    }

    #[test]
    fn windows_keep_the_bakes_before_and_dumps_are_bounded() {
        let mut p = Program::default();
        p.add(&bake(&[1; 4], &[7; 8], 1), 1, None);
        let w = p.next_window();
        assert_eq!(w.dispatches, 1);
        assert_eq!(p.dispatches, 0);
        // The first bake of the next window compares with the last of the window before.
        assert_eq!(p.add(&bake(&[1; 4], &[7; 8], 1), 2, Some(1)), None);
        assert_eq!(p.reads1, 1);
        let dumped = (0..20u8).filter(|i| p.add(&bake(&[*i; 4], &[7; 8], 1), 3 + u64::from(*i), Some(1)).is_some()).count();
        assert_eq!(dumped as u64, MOST_DUMPS);
        let d = dump(WATCHED[0], &bake(&[1; 4], &[7; 8], 1), Some(1), "first");
        assert!(d.contains("parts (first, 1 destination writes since the bake before); 0: words 00000004 00000004 00000040; 1: read whole view of 8 B, 8 B sum"), "{d}");
        assert!(d.contains("2: destination record 04030201 host texture 0x1; 3: read 4 B sum"), "{d}");
    }
}
