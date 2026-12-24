//! Where the camera is now, for the learning library's area map (the learning plan's A3,
//! 2026-12-23): a position any thread reads without a lock, the map cell it is in, a teleport
//! epoch, and the speed and heading the area thread works out for the loading ahead (A4).
//!
//! - **Who writes:** the title's render thread once a frame (`apps/cmac` `hooks`
//!   `frame_token_posting`, [`publish`]), only while the area map wants it ([`set_wanted`]):
//!   with the library off (NVIDIA's default) the hook costs one relaxed load.
//! - **Who reads:** DirectStorage's enqueue path reads [`cell_word`] (one relaxed load); the
//!   `cmac-library` thread reads [`now`] (a single-writer seqlock) every 100 ms.
//! - **Cells:** 64 m squares on the ground plane (x, y; world up is +Z), height ignored.
//!   A cell is a `u32`, `(cx << 16 | cy) ^ 0x8000_8000` with `cx`, `cy` as `i16`: the same word
//!   the library's `use.bin` keeps. [`NO_CELL`] (0) is never a real cell: it would need
//!   `cx = cy = -32768`, which [`CELL_LIMIT`] excludes.
//!
//! Privacy: the position lives only in these atomics and in the area map's file in the
//! player's cache folder; nothing here logs or records it.
//!
//! Cache: NONE (no translator source, no key).

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::{Acquire, Relaxed, Release}, fence};

/// Side of one map cell, metres. Part of the area map file's header: a change starts a new map.
pub const CELL_M: f32 = 64.0;
/// No cell: not published yet, not finite, or outside ±[`CELL_LIMIT`] cells.
pub const NO_CELL: u32 = 0;
/// Cells per axis each side of 0 (the `i16` range less two: ±2,097 km at 64 m).
pub const CELL_LIMIT: i32 = i16::MAX as i32 - 1;
/// A move longer than this between two published frames is a teleport (a load, a cut, the map).
pub const JUMP_M: f32 = 250.0;
/// Frames after a jump before the place counts as settled.
pub const SETTLE_FRAMES: u32 = 30;

/// The cell of a world (x, y); [`NO_CELL`] when not finite or beyond [`CELL_LIMIT`]. Pure.
pub fn cell_of(x: f32, y: f32) -> u32 {
    if !x.is_finite() || !y.is_finite() {
        return NO_CELL;
    }
    // Floor, not truncation: x = -0.5 is cell -1.
    let (cx, cy) = ((x / CELL_M).floor(), (y / CELL_M).floor());
    let limit = CELL_LIMIT as f32;
    if cx.abs() > limit || cy.abs() > limit {
        return NO_CELL;
    }
    pack(cx as i16, cy as i16)
}

/// The cell of (`cx`, `cy`); [`NO_CELL`] beyond [`CELL_LIMIT`]. Pure.
pub fn cell_at(cx: i32, cy: i32) -> u32 {
    if cx.abs() > CELL_LIMIT || cy.abs() > CELL_LIMIT {
        return NO_CELL;
    }
    pack(cx as i16, cy as i16)
}

fn pack(cx: i16, cy: i16) -> u32 {
    (u32::from(cx as u16) << 16 | u32::from(cy as u16)) ^ 0x8000_8000
}

/// The cell's (cx, cy) back, for neighbours (A4); `None` for [`NO_CELL`]. Pure.
pub fn cell_xy(cell: u32) -> Option<(i16, i16)> {
    if cell == NO_CELL {
        return None;
    }
    let w = cell ^ 0x8000_8000;
    Some(((w >> 16) as u16 as i16, w as u16 as i16))
}

/// A published position and our count of published frames.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Where {
    pub pos: [f32; 3],
    pub frame: u64,
}

/// The cell word's parts: cell, teleport epoch, settled.
pub fn unpack(word: u64) -> (u32, u16, bool) {
    (word as u32, (word >> 48) as u16, word >> 32 & 1 != 0)
}

fn pack_word(cell: u32, epoch: u16, settled: bool) -> u64 {
    u64::from(epoch) << 48 | u64::from(settled) << 32 | u64::from(cell)
}

/// The state; one static in the engine, fresh ones in the tests.
pub(crate) struct Place {
    wanted: AtomicBool,
    /// Seqlock over `pos`/`frame`: odd while the render thread writes.
    seq: AtomicU32,
    pos: [AtomicU32; 3],
    frame: AtomicU64,
    /// The enqueue path's word: epoch (u16) << 48 | settled << 32 | cell.
    cell: AtomicU64,
    /// Speed m/s (f32 bits) << 32 | heading (u16, 65,536 a turn); the area thread's.
    motion: AtomicU64,
    // The render thread's own (one writer; relaxed atomics so no `unsafe`).
    last: [AtomicU32; 3],
    since_jump: AtomicU32,
    epoch: AtomicU32,
}

impl Place {
    pub(crate) const fn new() -> Self {
        Self {
            wanted: AtomicBool::new(false),
            seq: AtomicU32::new(0),
            pos: [const { AtomicU32::new(0) }; 3],
            frame: AtomicU64::new(0),
            cell: AtomicU64::new(NO_CELL as u64),
            motion: AtomicU64::new(0),
            last: [const { AtomicU32::new(0) }; 3],
            since_jump: AtomicU32::new(0),
            epoch: AtomicU32::new(0),
        }
    }

    fn publish(&self, pos: [f32; 3]) {
        if !self.wanted.load(Relaxed) || pos.iter().any(|v| !v.is_finite()) {
            return;
        }
        let first = self.frame.load(Relaxed) == 0;
        let last = self.last.each_ref().map(|a| f32::from_bits(a.load(Relaxed)));
        let d = ((pos[0] - last[0]).powi(2) + (pos[1] - last[1]).powi(2)).sqrt();
        if !first && d > JUMP_M {
            self.epoch.fetch_add(1, Relaxed);
            self.since_jump.store(0, Relaxed);
        } else if first {
            self.since_jump.store(0, Relaxed);
        } else {
            let s = self.since_jump.load(Relaxed);
            self.since_jump.store(s.saturating_add(1), Relaxed);
        }
        let s = self.seq.load(Relaxed);
        self.seq.store(s.wrapping_add(1), Relaxed);
        fence(Release);
        for (a, v) in self.pos.iter().zip(pos) {
            a.store(v.to_bits(), Relaxed);
        }
        self.frame.fetch_add(1, Relaxed);
        self.seq.store(s.wrapping_add(2), Release);
        let settled = self.since_jump.load(Relaxed) >= SETTLE_FRAMES;
        self.cell.store(pack_word(cell_of(pos[0], pos[1]), self.epoch.load(Relaxed) as u16, settled), Relaxed);
        for (a, v) in self.last.iter().zip(pos) {
            a.store(v.to_bits(), Relaxed);
        }
    }

    fn now(&self) -> Option<Where> {
        for _ in 0..4 {
            let s1 = self.seq.load(Acquire);
            if s1 & 1 != 0 {
                std::hint::spin_loop();
                continue;
            }
            let pos = self.pos.each_ref().map(|a| f32::from_bits(a.load(Relaxed)));
            let frame = self.frame.load(Relaxed);
            fence(Acquire);
            if self.seq.load(Relaxed) == s1 {
                return (frame != 0).then_some(Where { pos, frame });
            }
        }
        None
    }

    /// Back to nothing published (a run's end; the tests).
    fn clear(&self) {
        self.wanted.store(false, Relaxed);
        self.cell.store(NO_CELL as u64, Relaxed);
        self.motion.store(0, Relaxed);
        self.frame.store(0, Relaxed);
        self.since_jump.store(0, Relaxed);
    }
}

static PLACE: Place = Place::new();

/// The area map wants positions (from `cmac-hle`'s `dstorage::area`, once the camera is known
/// for this build and the library is on).
pub fn set_wanted(on: bool) {
    if on {
        PLACE.wanted.store(true, Relaxed);
    } else {
        PLACE.clear();
    }
}

/// Whether the render thread should publish: one relaxed load (the hook's only cost while off).
#[inline]
pub fn wanted() -> bool {
    PLACE.wanted.load(Relaxed)
}

/// The render thread, once a frame: the camera's world position. Single writer.
pub fn publish(pos: [f32; 3]) {
    PLACE.publish(pos);
}

/// Any thread: the last position and its frame, or `None` (never published, or the writer was
/// mid-write four times in a row).
pub fn now() -> Option<Where> {
    PLACE.now()
}

/// Any thread: one relaxed load; [`unpack`] gives cell, epoch and settled.
#[inline]
pub fn cell_word() -> u64 {
    PLACE.cell.load(Relaxed)
}

/// The area thread: speed (m/s) and heading (65,536 a turn, 0 along +x, counter-clockwise).
pub fn set_motion(speed_mps: f32, heading: u16) {
    PLACE.motion.store(u64::from(speed_mps.to_bits()) << 32 | u64::from(heading), Relaxed);
}

/// The loading ahead: speed (m/s) and heading as [`set_motion`] gave them.
pub fn motion() -> (f32, u16) {
    let w = PLACE.motion.load(Relaxed);
    (f32::from_bits((w >> 32) as u32), w as u16)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells_floor_and_pack_with_the_sign_bit_flipped() {
        let xy = |x, y| cell_xy(cell_of(x, y));
        assert_eq!(xy(0.0, 0.0), Some((0, 0)));
        assert_eq!(xy(63.9, 0.0), Some((0, 0)));
        assert_eq!(xy(64.0, 0.0), Some((1, 0)));
        assert_eq!(xy(-0.1, -0.1), Some((-1, -1)));
        assert_eq!(xy(-64.0, -64.0), Some((-1, -1)));
        assert_eq!(xy(-64.1, 0.0), Some((-2, 0)));
        assert_eq!(cell_of(f32::NAN, 0.0), NO_CELL);
        assert_eq!(cell_of(0.0, f32::INFINITY), NO_CELL);
        let far = (CELL_LIMIT as f32 + 1.0) * CELL_M;
        assert_eq!(cell_of(far, 0.0), NO_CELL);
        assert_eq!(cell_of(0.0, -far), NO_CELL);
        assert_ne!(cell_of(-1.0, -1.0), NO_CELL, "(-1, -1) is a real cell");
        assert_eq!(cell_of(-1.0, -1.0), 0x7fff_7fff);
        assert_eq!(cell_of(0.0, 0.0), 0x8000_8000, "the library's use.bin packing");
        assert_eq!(cell_xy(NO_CELL), None);
        for cx in [-CELL_LIMIT, -300, -1, 0, 1, 77, CELL_LIMIT] {
            for cy in [-CELL_LIMIT, -2, 0, 5, CELL_LIMIT] {
                let c = cell_at(cx, cy);
                assert_ne!(c, NO_CELL);
                assert_eq!(cell_xy(c), Some((cx as i16, cy as i16)));
                assert_eq!(cell_of(cx as f32 * CELL_M + 1.0, cy as f32 * CELL_M + 1.0), c);
            }
        }
        assert_eq!(cell_at(CELL_LIMIT + 1, 0), NO_CELL);
    }

    #[test]
    fn publish_then_now_and_the_cell_word() {
        let p = Place::new();
        p.publish([1.0, 2.0, 3.0]);
        assert_eq!(p.now(), None, "nothing while not wanted");
        p.wanted.store(true, Relaxed);
        p.publish([1.0, 2.0, 3.0]);
        assert_eq!(p.now(), Some(Where { pos: [1.0, 2.0, 3.0], frame: 1 }));
        p.publish([100.0, 2.0, 3.0]);
        assert_eq!(p.now().map(|w| w.frame), Some(2));
        let (cell, epoch, settled) = unpack(p.cell.load(Relaxed));
        assert_eq!((cell, epoch, settled), (cell_of(100.0, 2.0), 0, false));
        p.publish([f32::NAN, 0.0, 0.0]);
        assert_eq!(p.now().map(|w| w.frame), Some(2), "a position not finite changes nothing");
    }

    #[test]
    fn a_jump_raises_the_epoch_and_settles_after_its_frames() {
        let p = Place::new();
        p.wanted.store(true, Relaxed);
        for i in 0..=SETTLE_FRAMES {
            p.publish([i as f32, 0.0, 0.0]);
        }
        assert_eq!(unpack(p.cell.load(Relaxed)).1, 0);
        assert!(unpack(p.cell.load(Relaxed)).2, "settled");
        p.publish([230.0, 0.0, 0.0]);
        assert_eq!(unpack(p.cell.load(Relaxed)).1, 0, "200 m: the same epoch");
        p.publish([600.0, 0.0, 0.0]);
        let (_, epoch, settled) = unpack(p.cell.load(Relaxed));
        assert_eq!((epoch, settled), (1, false), "over 250 m: a teleport");
        for i in 0..SETTLE_FRAMES {
            p.publish([600.0 + i as f32, 0.0, 0.0]);
        }
        assert!(unpack(p.cell.load(Relaxed)).2, "settled again");
    }

    /// A reader never sees a torn position (a property, not a time).
    #[test]
    fn the_seqlock_never_tears() {
        let p = Place::new();
        p.wanted.store(true, Relaxed);
        std::thread::scope(|s| {
            s.spawn(|| {
                for n in 0..200_000u32 {
                    let v = (n % 200) as f32;
                    p.publish([v, v, v]);
                }
            });
            s.spawn(|| {
                for _ in 0..200_000 {
                    if let Some(w) = p.now() {
                        assert!(w.pos[0] == w.pos[1] && w.pos[1] == w.pos[2], "{w:?}");
                    }
                }
            });
        });
    }

    #[test]
    fn motion_round_trips() {
        set_motion(12.5, 40_000);
        assert_eq!(motion(), (12.5, 40_000));
        set_motion(0.0, 0);
    }
}
