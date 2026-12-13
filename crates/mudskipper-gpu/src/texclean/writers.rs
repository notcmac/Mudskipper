//! Who wrote title memory, and when (2026-12-13): for each 64 KiB of title
//! memory, the frame each kind of writer last wrote there, kept in a fixed
//! table of atomics (no lock, no allocation: the guards' fault handler and
//! the runtime's threads with their locks held call it). Asked when a look
//! finds a texture picked by index changed late (`crate::draw::late_find`):
//! what wrote its memory since its upload. Always on (it is the attribution
//! the cleaner's switch does not change).
//!
//! A unit shared by two texture's memory names the writers of both; a unit
//! whose cell another unit took since (the table is direct-mapped) is not
//! known (the latest wins). Frames are kept in 32 bits.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};

/// What wrote title memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Writer {
    /// A DirectStorage read landed (`mudskipper_hle`'s dstorage: into an
    /// address, or into physical pages at every address the title shows
    /// them).
    Ds = 0,
    /// A file read landed (`mudskipper_hle`'s files).
    File,
    /// The title's processor wrote a block our guards had made read-only
    /// (a fault opened it, or our handler made the store).
    Guard,
    /// One of the title's copies done by us at its submission, or shader
    /// writes copied back into title memory.
    Copy,
    /// A read back or a texture shaders wrote put into title memory by us
    /// once a list had run.
    Back,
    /// A notice to the texture pass (the runtime mapped, unmapped or is to
    /// write the memory: `crate::descriptor::host::remapped`).
    Notice,
    /// The streaming pager handed the memory out to a new map (the bytes
    /// are the last owner's until it is written).
    Pager,
}

/// How many [`Writer`]s there are, and their names in the log.
pub(crate) const WRITERS: usize = 7;
pub(crate) const NAMES: [&str; WRITERS] = ["ds", "file", "guard", "copy", "back", "notice", "pager"];

/// The unit: 64 KiB.
const SHIFT: u32 = 16;
/// Cells of the table (2.3 MB): 4 GiB of title memory at one unit a cell.
const CELLS: usize = 1 << 16;
/// The most units one write or one question goes over (256 MiB).
const MOST_UNITS: u64 = 4096;

struct Cell {
    /// The unit + 1 (0: none).
    tag: AtomicU64,
    /// The frame + 1 each writer last wrote the unit in (low 32 bits; 0:
    /// never).
    frames: [AtomicU32; WRITERS],
}

static TABLE: [Cell; CELLS] = [const { Cell { tag: AtomicU64::new(0), frames: [const { AtomicU32::new(0) }; WRITERS] } }; CELLS];

fn cell_of(unit: u64) -> &'static Cell {
    &TABLE[(unit.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> (64 - 16)) as usize & (CELLS - 1)]
}

/// The units of `[at, at + len)`, at most [`MOST_UNITS`].
fn units(at: u64, len: u64) -> std::ops::RangeInclusive<u64> {
    let first = at >> SHIFT;
    let last = at.saturating_add(len.max(1) - 1) >> SHIFT;
    first..=last.min(first + MOST_UNITS - 1)
}

/// `writer` wrote `[at, at + len)` in `frame`. Atomics alone.
pub(crate) fn note(writer: Writer, at: u64, len: u64, frame: u64) {
    if len == 0 {
        return;
    }
    let stamp = (frame as u32).wrapping_add(1).max(1);
    for unit in units(at, len) {
        let cell = cell_of(unit);
        if cell.tag.load(Relaxed) != unit + 1 {
            // Taken over: what the cell knew was another unit's.
            cell.tag.store(unit + 1, Relaxed);
            for f in &cell.frames {
                f.store(0, Relaxed);
            }
        }
        cell.frames[writer as usize].store(stamp, Relaxed);
    }
}

/// Of `[at, at + len)`, how many frames before `frame` each writer last
/// wrote it, if it did at or after frame `since` (an upload's: a write in
/// the upload's own frame is counted, it may have come after the upload).
pub(crate) fn since(at: u64, len: u64, since: u64, frame: u64) -> [Option<u64>; WRITERS] {
    let mut latest = [None; WRITERS];
    for unit in units(at, len) {
        let cell = cell_of(unit);
        if cell.tag.load(Relaxed) != unit + 1 {
            continue;
        }
        for (l, f) in latest.iter_mut().zip(&cell.frames) {
            let stamp = f.load(Relaxed);
            if stamp == 0 {
                continue;
            }
            // Back to a whole frame number: the latest one with these low
            // 32 bits no later than `frame`.
            let low = u64::from(stamp - 1);
            let high = frame & !0xFFFF_FFFF;
            let written = if high | low > frame { (high | low).saturating_sub(1 << 32) } else { high | low };
            if written >= since && written <= frame {
                *l = Some(l.map_or(written, |w: u64| w.max(written)));
            }
        }
    }
    latest.map(|w| w.map(|w| frame - w))
}

/// [`since`] as the LATE FIND line says it: `ds 3f ago, guard 12f ago`, or
/// `none known`; with `shader` frames ago if the card's shader writes
/// landed there since (`crate::land`, asked by the caller). Also the
/// writers' bits (bit [`WRITERS`]: the shaders').
pub(crate) fn text(ago: &[Option<u64>; WRITERS], shader: Option<u64>) -> (String, u32) {
    let mut parts = Vec::new();
    let mut bits = 0u32;
    for (i, a) in ago.iter().enumerate() {
        if let Some(a) = a {
            parts.push(format!("{} {a}f ago", NAMES[i]));
            bits |= 1 << i;
        }
    }
    if let Some(a) = shader {
        parts.push(format!("shader {a}f ago"));
        bits |= 1 << WRITERS;
    }
    if parts.is_empty() { ("none known".to_owned(), 0) } else { (parts.join(", "), bits) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A writer's last frame is known for its units alone, and from the
    /// frame asked about on.
    #[test]
    fn writers_are_known_by_their_units_and_frames() {
        // High in the address space, where no other test notes anything.
        let base = 0x7A00_0000_0000u64;
        note(Writer::Ds, base + 0x1_0000, 0x2_0000, 100);
        note(Writer::Guard, base + 0x2_8000, 16, 105);
        let ago = since(base + 0x1_0000, 0x1_0000, 90, 110);
        assert_eq!(ago[Writer::Ds as usize], Some(10));
        assert_eq!(ago[Writer::Guard as usize], None, "another unit");
        let ago = since(base + 0x2_0000, 0x1_0000, 90, 110);
        assert_eq!((ago[Writer::Ds as usize], ago[Writer::Guard as usize]), (Some(10), Some(5)));
        // Before the upload: not counted.
        assert_eq!(since(base + 0x1_0000, 1, 101, 110)[Writer::Ds as usize], None);
        assert_eq!(since(base + 0x10_0000, 0x1_0000, 0, 110), [None; WRITERS], "nothing written there");
        let (said, bits) = text(&since(base + 0x2_0000, 0x1_0000, 90, 110), Some(2));
        assert_eq!(said, "ds 10f ago, guard 5f ago, shader 2f ago");
        assert_eq!(bits, 1 | 1 << 2 | 1 << WRITERS);
        assert_eq!(text(&[None; WRITERS], None), ("none known".to_owned(), 0));
    }

    /// Frames past 32 bits come back whole.
    #[test]
    fn frames_past_32_bits_come_back_whole() {
        let base = 0x7A10_0000_0000u64;
        let frame = (5u64 << 32) + 7;
        note(Writer::Copy, base, 1, frame - 5);
        assert_eq!(since(base, 1, frame - 20, frame)[Writer::Copy as usize], Some(5));
        // Written just before a wrap of the low bits.
        note(Writer::Back, base, 1, (5u64 << 32) - 3);
        assert_eq!(since(base, 1, 0, frame)[Writer::Back as usize], Some(10));
    }
}
