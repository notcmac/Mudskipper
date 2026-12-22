//! Lane rw-coldon (2026-12-20): the write journal's cold blocks
//! (`MUD_ASK_COLD`, on by default since 2026-12-20; the GPU crate's
//! `watch::cold`) against the textures found stale (event 280,
//! `cold_blocks`; `late_find`).
//!
//! A cold block is title memory made read-only for being quiet, which no
//! kernel asking walks: it counts as unwritten. That is exact only if every
//! write into it opens it first (a fault, or a kernel or our write told
//! before). A write that slipped past would leave a texture's change unseen:
//! a stale texture whose memory stayed cold from its upload to the late find
//! is that hidden write. The detector checks every late find (the fill hold's
//! releases left out, as `stale_texture` does) against the blocks of its
//! texture (its re-uploads' size, else the first 64 KiB): warns when one
//! stayed cold all through, else says no stale texture lay in a cold block.
//! A window where crumbs were dropped (more than 128 between two askings) is
//! counted apart, as not known.

use super::{Severity, Step, Verdict, View};
use crate::payload::{NONE16, unpack_u16x4};
use crate::schema::{EventKind, EventRec};
use std::collections::{BTreeMap, BTreeSet};

/// A crumb's kind (the event's `aux`; the GPU crate's `watch::cold`).
pub mod kind {
    pub const COLD: u16 = 0;
    pub const FAULT: u16 = 1;
    pub const WRITES: u16 = 2;
    pub const CHANGED: u16 = 3;
    pub const UNDONE: u16 = 4;
    pub const OFF: u16 = 5;
}

/// The block unit: 64 KiB.
const BLOCK_SHIFT: u32 = 16;

/// What a late find's window saw of its texture's blocks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Seen {
    /// No block of it cold in the window.
    Clear,
    /// A block cold for part of the window, opened (or made cold) in it.
    Opened,
    /// Crumbs dropped in the window: not known.
    Unknown,
    /// A block cold from before the upload to the find, never opened.
    Hidden,
}

/// The blocks' changes, by block: (frame, cold), in order.
pub struct Timeline {
    blocks: BTreeMap<u64, Vec<(u64, bool)>>,
    /// Frames at which every block was opened (the switch went off).
    all_open: Vec<u64>,
    /// (event frame, dropped so far), in order.
    dropped: Vec<(u64, u64)>,
}

impl Timeline {
    pub fn new(events: &[&EventRec]) -> Timeline {
        let mut blocks: BTreeMap<u64, Vec<(u64, bool)>> = BTreeMap::new();
        let mut all_open = Vec::new();
        let mut dropped = Vec::new();
        for e in events {
            dropped.push((u64::from(e.frame), e.p[3]));
            let at = e.p[2];
            if e.aux == kind::OFF {
                all_open.push(at);
                continue;
            }
            let first = e.p[0] >> BLOCK_SHIFT;
            for b in first..first + e.p[1] {
                blocks.entry(b).or_default().push((at, e.aux == kind::COLD));
            }
        }
        for v in blocks.values_mut() {
            // (Stable: the order sent stands within a frame.)
            v.sort_by_key(|c| c.0);
        }
        all_open.sort_unstable();
        Timeline { blocks, all_open, dropped }
    }

    /// Whether crumbs were dropped between frames `from` and `to`.
    fn holes(&self, from: u64, to: u64) -> bool {
        let before = self.dropped.iter().filter(|d| d.0 < from).map(|d| d.1).max().unwrap_or(0);
        let after = self.dropped.iter().filter(|d| d.0 > to).map(|d| d.1).min().or_else(|| self.dropped.iter().map(|d| d.1).max()).unwrap_or(0);
        after > before
    }

    /// What block `b` saw over `[from, to]`.
    fn block(&self, b: u64, from: u64, to: u64) -> Seen {
        let Some(changes) = self.blocks.get(&b) else {
            return Seen::Clear;
        };
        let off_in = |a: u64, z: u64| self.all_open.iter().any(|&f| f > a && f <= z);
        // Cold at the upload: made cold before it, not opened since.
        let last_before = changes.iter().rev().find(|c| c.0 < from);
        let cold_at_upload = last_before.is_some_and(|c| c.1 && !off_in(c.0, from));
        let changed_in = changes.iter().any(|c| c.0 >= from && c.0 <= to);
        if cold_at_upload && !changed_in && !off_in(from, to) {
            return Seen::Hidden;
        }
        if cold_at_upload || changes.iter().any(|c| c.1 && c.0 >= from && c.0 <= to) {
            return Seen::Opened;
        }
        Seen::Clear
    }

    /// What the blocks `[address, address + bytes)` saw over `[from, to]`.
    pub fn texture(&self, address: u64, bytes: u64, from: u64, to: u64) -> Seen {
        let first = address >> BLOCK_SHIFT;
        let last = (address + bytes.max(1) - 1) >> BLOCK_SHIFT;
        let seen = (first..=last).map(|b| self.block(b, from, to)).max().unwrap_or(Seen::Clear);
        if seen != Seen::Clear && seen != Seen::Opened && self.holes(from, to) { Seen::Unknown } else { seen }
    }
}

/// The detector (175).
pub fn cold_blocks(view: &View<'_>) -> Vec<Verdict> {
    let crumbs: Vec<&EventRec> = view.events_of(EventKind::ColdBlocks).collect();
    let (Some(first), Some(last)) = (crumbs.first(), crumbs.last()) else {
        return Vec::new();
    };
    let line = Timeline::new(&crumbs);
    let mut by_kind = [0u64; 6];
    for e in &crumbs {
        if let Some(n) = by_kind.get_mut(usize::from(e.aux)) {
            *n += if e.aux == kind::OFF { 1 } else { e.p[1] };
        }
    }
    let dropped = crumbs.iter().map(|e| e.p[3]).max().unwrap_or(0);
    // Each texture's size, from its re-uploads.
    let mut bytes: BTreeMap<u64, u64> = BTreeMap::new();
    for e in view.events_of(EventKind::Reupload) {
        let b = bytes.entry(e.p[1]).or_default();
        *b = (*b).max(e.p[2]);
    }
    let mut found: BTreeMap<Seen, (u64, BTreeSet<u64>)> = BTreeMap::new();
    let mut hidden_steps = Vec::new();
    for e in view.events_of(EventKind::LateFind).filter(|e| !super::texture::is_hold_release(e)) {
        let (address, find) = (e.p[1], u64::from(e.frame));
        let after = unpack_u16x4(e.p[2])[0];
        let upload = if after == NONE16 { find } else { find.saturating_sub(after) };
        let size = bytes.get(&address).copied().unwrap_or(1 << BLOCK_SHIFT);
        let seen = line.texture(address, size, upload, find);
        let f = found.entry(seen).or_default();
        f.0 += 1;
        f.1.insert(address);
        if seen == Seen::Hidden && hidden_steps.len() < 10 {
            hidden_steps.push(Step {
                us: e.us,
                frame: find,
                text: format!("slot {} @{address:#x}: its memory cold (read-only) from frame {upload} (the upload) to {find} (the late find), never opened", e.p[0]),
            });
        }
    }
    let count = |s: Seen| found.get(&s).map_or((0, 0), |f| (f.0, f.1.len()));
    let (hidden, hidden_tex) = count(Seen::Hidden);
    let (opened, opened_tex) = count(Seen::Opened);
    let (unknown, unknown_tex) = count(Seen::Unknown);
    let (clear, clear_tex) = count(Seen::Clear);
    let finds = hidden + opened + unknown + clear;
    let mut v = if hidden > 0 {
        let mut v = Verdict::new(
            Severity::Warning,
            format!(
                "a stale texture's memory was in a cold block: {hidden_tex} texture{} ({hidden} late find{}) stayed read-only from upload to find, never opened (a hidden write)",
                if hidden_tex == 1 { "" } else { "s" },
                if hidden == 1 { "" } else { "s" }
            ),
        );
        v.cause = "a write into a block the write journal made read-only for being quiet (MUD_ASK_COLD) that did not open it first: the asking counted the block unwritten and the texture's change was not seen".into();
        v.next.push("Turn MUD_ASK_COLD off (0) for a run and compare the stale_texture verdict; find the writer that bypasses kernel_writing (crates/mudskipper-gpu/src/watch/cold.rs)".into());
        v.confidence = if dropped > 0 { 0.6 } else { 0.8 };
        v.steps = hidden_steps;
        v
    } else {
        let mut v = Verdict::new(
            Severity::Info,
            format!("no stale texture lay in a cold block ({finds} late find{} checked)", if finds == 1 { "" } else { "s" }),
        );
        v.cause = "the write journal's cold blocks (MUD_ASK_COLD): every write into one opened it first".into();
        v.confidence = if unknown > 0 { 0.6 } else { 0.8 };
        v
    };
    v.what = format!(
        "Blocks made cold {}, opened by a write fault {}, for the kernel's or our writes {}, as title memory changed {}, after a failed asking {}, all at once {} time{}; \
         {} crumb{} dropped. Late finds: {clear} on {clear_tex} texture{} with no block cold, {opened} on {opened_tex} with a block cold for part of the window and \
         opened (the normal path), {unknown} on {unknown_tex} not known (crumbs dropped), {hidden} on {hidden_tex} cold all through.",
        by_kind[0],
        by_kind[1],
        by_kind[2],
        by_kind[3],
        by_kind[4],
        by_kind[5],
        if by_kind[5] == 1 { "" } else { "s" },
        dropped,
        if dropped == 1 { "" } else { "s" },
        if clear_tex == 1 { "" } else { "s" },
    );
    if finds == 0 {
        v.missing.push("late finds (none in this run)".into());
    }
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.key = "cold_blocks".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;
    use crate::payload::pack_u16x4;

    fn ev(id: u64, frame: u32, kind: EventKind, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id, us: id * 1000, frame, kind: kind as u16, aux, p, ..EventRec::default() }
    }

    fn view<'a>(events: &'a [EventRec]) -> View<'a> {
        View { frames: &[], events, history: &[], source: Source::None, online: false }
    }

    /// A crumb sent at `frame` for a change at `at`.
    fn crumb(id: u64, frame: u32, why: u16, address: u64, blocks: u64, at: u64, dropped: u64) -> EventRec {
        ev(id, frame, EventKind::ColdBlocks, why, [address, blocks, at, dropped])
    }

    /// A late find at `frame`, `after` frames after the upload.
    fn late(id: u64, frame: u32, address: u64, after: u64) -> EventRec {
        ev(id, frame, EventKind::LateFind, 0, [3, address, pack_u16x4(after, 1, 2, NONE16), 0])
    }

    #[test]
    fn no_crumbs_say_nothing() {
        assert!(cold_blocks(&view(&[late(1, 100, 0x10000, 4)])).is_empty());
    }

    #[test]
    fn a_block_cold_from_upload_to_find_is_a_hidden_write() {
        let e = [
            // 0x20000..0x40000 cold at frame 10, never opened.
            crumb(1, 11, kind::COLD, 0x20000, 2, 10, 0),
            late(2, 100, 0x30000, 8),
        ];
        let v = cold_blocks(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("1 texture (1 late find) stayed read-only"), "{}", v[0].title);
        assert!(v[0].steps[0].text.contains("from frame 92 (the upload) to 100"), "{:?}", v[0].steps);
    }

    #[test]
    fn a_block_opened_by_a_fault_is_the_normal_path() {
        let e = [
            crumb(1, 11, kind::COLD, 0x20000, 2, 10, 0),
            // Opened by the title's write fault after the upload.
            crumb(2, 96, kind::FAULT, 0x30000, 1, 95, 0),
            late(3, 100, 0x30000, 8),
            // Another texture, in memory never cold.
            late(4, 100, 0x900000, 8),
        ];
        let v = cold_blocks(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.starts_with("no stale texture lay in a cold block (2 late finds checked)"), "{}", v[0].title);
        assert!(v[0].what.contains("1 on 1 texture with no block cold, 1 on 1 with a block cold for part"), "{}", v[0].what);
        assert!(v[0].what.contains("opened by a write fault 1"), "{}", v[0].what);
    }

    #[test]
    fn the_switch_going_off_opens_all_and_drops_make_it_unknown() {
        // Every block opened at frame 50: not cold at the upload (92).
        let e = [crumb(1, 11, kind::COLD, 0x20000, 2, 10, 0), crumb(2, 51, kind::OFF, 0, 0, 50, 0), late(3, 100, 0x30000, 8)];
        assert_eq!(cold_blocks(&view(&e))[0].severity, Severity::Info);
        // Crumbs dropped between the upload and the find: not known.
        let e = [crumb(1, 11, kind::COLD, 0x20000, 2, 10, 0), late(2, 100, 0x30000, 8), crumb(3, 120, kind::COLD, 0x800000, 1, 119, 3)];
        let v = cold_blocks(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].what.contains("1 on 1 not known (crumbs dropped)") && v[0].what.contains("3 crumbs dropped"), "{}", v[0].what);
    }

    #[test]
    fn a_texture_spans_the_blocks_of_its_reupload_size() {
        let e = [
            // The texture at 0x100000, 256 KiB (4 blocks): its last block cold.
            ev(1, 5, EventKind::Reupload, 0, [3, 0x100000, 256 << 10, 0]),
            crumb(2, 11, kind::COLD, 0x130000, 1, 10, 0),
            late(3, 100, 0x100000, 8),
        ];
        assert_eq!(cold_blocks(&view(&e))[0].severity, Severity::Warning);
        // Without the size only its first block: clear.
        assert_eq!(cold_blocks(&view(&e[1..]))[0].severity, Severity::Info);
    }
}
