//! Bounded lock-free rings of fixed-size records (2026-12-18).
//!
//! Any number of threads push; a push is one `fetch_add` and `W + 2` atomic
//! stores, never a lock or an allocation. Each slot is a small seqlock: its
//! sequence word says which record (by index) is in it and whether it is
//! being written, so a reader (the `mud-bb` thread, or a case snapshot) copies
//! records without stopping writers and drops any it caught half-written or
//! already overwritten. A ring keeps the newest `capacity` records.
//!
//! (A writer that stalls for a whole lap of the ring could leave its slot
//! torn; with rings of thousands of slots that is not met in practice, and a
//! reader would see the sequence mismatch.)

use std::sync::atomic::{AtomicU64, Ordering, fence};

struct Slot<const W: usize> {
    /// 0: never written; `2i + 1`: record `i` being written; `2i + 2`: record `i` in it.
    seq: AtomicU64,
    w: [AtomicU64; W],
}

/// A ring of records of `W` words.
pub struct Ring<const W: usize> {
    head: AtomicU64,
    mask: u64,
    slots: Box<[Slot<W>]>,
}

/// What [`Ring::read`] found at an index.
#[derive(Debug, PartialEq, Eq)]
pub enum Read<const W: usize> {
    Ready([u64; W]),
    /// Not pushed yet, or being written.
    NotYet,
    /// Overwritten by a newer record.
    Gone,
}

impl<const W: usize> Ring<W> {
    /// Bytes one slot takes.
    pub const SLOT_BYTES: usize = (W + 1) * 8;

    /// A ring of `capacity` records, rounded down to a power of two (16 at least).
    pub fn with_capacity(capacity: usize) -> Self {
        let cap = capacity.max(16);
        let cap = if cap.is_power_of_two() { cap } else { cap.next_power_of_two() / 2 };
        let slots = (0..cap)
            .map(|_| Slot { seq: AtomicU64::new(0), w: std::array::from_fn(|_| AtomicU64::new(0)) })
            .collect();
        Ring { head: AtomicU64::new(0), mask: cap as u64 - 1, slots }
    }

    /// A ring of at most `bytes` of slots.
    pub fn for_bytes(bytes: usize) -> Self {
        Self::with_capacity(bytes / Self::SLOT_BYTES)
    }

    pub fn capacity(&self) -> u64 {
        self.mask + 1
    }

    /// Records pushed so far (the next record's index).
    pub fn head(&self) -> u64 {
        self.head.load(Ordering::Acquire)
    }

    /// The oldest index still held (if it has not been overwritten meanwhile).
    pub fn oldest(&self) -> u64 {
        self.head().saturating_sub(self.capacity())
    }

    /// Pushes a record; gives its index (0, 1, 2 …).
    #[inline]
    pub fn push(&self, words: &[u64; W]) -> u64 {
        let i = self.head.fetch_add(1, Ordering::AcqRel);
        let slot = &self.slots[(i & self.mask) as usize];
        slot.seq.store(2 * i + 1, Ordering::Relaxed);
        fence(Ordering::Release);
        for (a, v) in slot.w.iter().zip(words) {
            a.store(*v, Ordering::Relaxed);
        }
        slot.seq.store(2 * i + 2, Ordering::Release);
        i
    }

    /// The record at index `i`.
    pub fn read(&self, i: u64) -> Read<W> {
        let slot = &self.slots[(i & self.mask) as usize];
        let want = 2 * i + 2;
        let s1 = slot.seq.load(Ordering::Acquire);
        if s1 < want {
            return Read::NotYet;
        }
        if s1 > want {
            return Read::Gone;
        }
        let words = std::array::from_fn(|k| slot.w[k].load(Ordering::Relaxed));
        fence(Ordering::Acquire);
        if slot.seq.load(Ordering::Relaxed) != s1 {
            return Read::Gone;
        }
        Read::Ready(words)
    }

    /// A copy of every record held, oldest first, with its index (records
    /// half-written or overwritten during the copy are left out).
    pub fn snapshot(&self) -> Vec<(u64, [u64; W])> {
        let head = self.head();
        let from = head.saturating_sub(self.capacity());
        let mut out = Vec::with_capacity((head - from) as usize);
        for i in from..head {
            if let Read::Ready(w) = self.read(i) {
                out.push((i, w));
            }
        }
        out
    }
}

/// A reader's place in a ring (the `mud-bb` thread keeps one per ring).
#[derive(Debug, Default, Clone)]
pub struct Cursor {
    /// The next index to read.
    pub next: u64,
    /// Records lost so far: overwritten before they were read.
    pub lost: u64,
    stuck_at: u64,
    stuck_ticks: u32,
}

impl Cursor {
    /// Ticks a slot may stay half-written before it is counted lost and skipped.
    const STUCK_TICKS: u32 = 3;

    /// Appends every record pushed since the last drain to `out` (with its
    /// index), oldest first; stops at a record still being written (it is
    /// read next time).
    pub fn drain<const W: usize>(&mut self, ring: &Ring<W>, out: &mut Vec<(u64, [u64; W])>) {
        let head = ring.head();
        let oldest = head.saturating_sub(ring.capacity());
        if self.next < oldest {
            self.lost += oldest - self.next;
            self.next = oldest;
        }
        while self.next < head {
            match ring.read(self.next) {
                Read::Ready(w) => out.push((self.next, w)),
                Read::Gone => self.lost += 1,
                Read::NotYet => {
                    if self.stuck_at == self.next {
                        self.stuck_ticks += 1;
                    } else {
                        self.stuck_at = self.next;
                        self.stuck_ticks = 1;
                    }
                    if self.stuck_ticks < Self::STUCK_TICKS {
                        return;
                    }
                    self.lost += 1;
                }
            }
            self.next += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn capacity_rounds_down_to_a_power_of_two() {
        assert_eq!(Ring::<2>::with_capacity(100).capacity(), 64);
        assert_eq!(Ring::<2>::with_capacity(64).capacity(), 64);
        assert_eq!(Ring::<2>::with_capacity(1).capacity(), 16);
        assert_eq!(Ring::<7>::for_bytes(64 * 1024).capacity(), 1024);
    }

    #[test]
    fn push_read_and_wrap() {
        let r = Ring::<2>::with_capacity(16);
        assert_eq!(r.read(0), Read::NotYet);
        for i in 0..40u64 {
            assert_eq!(r.push(&[i, i * 10]), i);
        }
        assert_eq!(r.head(), 40);
        assert_eq!(r.oldest(), 24);
        assert_eq!(r.read(23), Read::Gone);
        assert_eq!(r.read(24), Read::Ready([24, 240]));
        assert_eq!(r.read(39), Read::Ready([39, 390]));
        assert_eq!(r.read(40), Read::NotYet);
        let snap = r.snapshot();
        assert_eq!(snap.len(), 16);
        assert_eq!(snap.first().unwrap().0, 24);
        assert!(snap.windows(2).all(|w| w[1].0 == w[0].0 + 1 && w[1].1[0] == w[1].0));
    }

    #[test]
    fn cursor_counts_overwritten_records() {
        let r = Ring::<1>::with_capacity(16);
        let mut c = Cursor::default();
        let mut out = Vec::new();
        for i in 0..10 {
            r.push(&[i]);
        }
        c.drain(&r, &mut out);
        assert_eq!(out.len(), 10);
        assert_eq!(c.lost, 0);
        out.clear();
        for i in 10..50 {
            r.push(&[i]);
        }
        c.drain(&r, &mut out);
        assert_eq!(c.lost, 50 - 16 - 10);
        assert_eq!(out.len(), 16);
        assert_eq!(out[0].1, [34]);
        assert_eq!(c.next, 50);
    }

    #[test]
    fn many_writers_lose_nothing_within_capacity() {
        let r = Arc::new(Ring::<3>::with_capacity(1 << 14));
        let threads: Vec<_> = (0..8u64)
            .map(|t| {
                let r = r.clone();
                std::thread::spawn(move || {
                    for k in 0..1000u64 {
                        r.push(&[t, k, t ^ k]);
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        let mut c = Cursor::default();
        let mut out = Vec::new();
        c.drain(&r, &mut out);
        assert_eq!(out.len(), 8000);
        assert!(out.iter().all(|(_, w)| w[2] == w[0] ^ w[1]));
    }
}
