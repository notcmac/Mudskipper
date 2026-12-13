//! The cleaner's pace (2026-12-13): how many bytes it may hash ([`Budget`],
//! `MUD_TEX_CLEANER_MB_S`) and which of its orders it serves next
//! ([`Plan`]). Pure, with the time given: tested as it is.

use super::registry::Tier;

/// The bytes the cleaner may hash: a bucket that fills at the rate asked
/// for, and holds at most [`Budget::BURST_US`] of it.
#[derive(Debug)]
pub(crate) struct Budget {
    /// Bytes a second.
    rate: u64,
    /// Bytes in the bucket, and the time it was last filled (µs).
    tokens: u64,
    at_us: u64,
}

impl Budget {
    /// At most this long of the rate in the bucket: 50 ms.
    const BURST_US: u64 = 50_000;

    pub(crate) fn new(bytes_per_second: u64, now_us: u64) -> Budget {
        Budget { rate: bytes_per_second.max(1 << 20), tokens: 0, at_us: now_us }
    }

    fn cap(&self) -> u64 {
        (self.rate.saturating_mul(Self::BURST_US) / 1_000_000).max(64 << 10)
    }

    fn fill(&mut self, now_us: u64) {
        let gone = now_us.saturating_sub(self.at_us);
        if gone == 0 {
            return;
        }
        let more = u64::try_from(u128::from(self.rate) * u128::from(gone) / 1_000_000).unwrap_or(u64::MAX);
        self.tokens = self.tokens.saturating_add(more).min(self.cap());
        self.at_us = now_us;
    }

    /// `bytes` to hash at `now_us`: `None` when they are taken, else how
    /// long to wait (µs) before they would be.
    pub(crate) fn take(&mut self, bytes: u64, now_us: u64) -> Option<u64> {
        self.fill(now_us);
        // (More than the bucket holds is taken from a full one.)
        let bytes = bytes.min(self.cap());
        if self.tokens >= bytes {
            self.tokens -= bytes;
            return None;
        }
        let short = bytes - self.tokens;
        Some((u128::from(short) * 1_000_000).div_ceil(u128::from(self.rate)) as u64)
    }
}

/// How often the offenders' round and the recent textures' round start at
/// most, in milliseconds.
pub(crate) const OFFENDERS_EVERY_MS: u64 = 50;
pub(crate) const RECENT_EVERY_MS: u64 = 250;
/// The rest's share of the bytes hashed lately (in quarters) below which
/// the rest is served first.
const REST_QUARTERS: u64 = 1;
/// The bytes hashed lately halve every this many milliseconds.
const HALF_MS: u64 = 1_000;

/// Which order the cleaner serves next: the offenders' round when due (each
/// round starts [`OFFENDERS_EVERY_MS`] after the last one ended), then the
/// recent textures' round ([`RECENT_EVERY_MS`]), else the rest; but the rest
/// gets a quarter of the bytes at least, so a long list of offenders cannot
/// keep it from ever coming round.
#[derive(Debug, Default)]
pub(crate) struct Plan {
    /// When the offenders' and the recent ones' rounds are due next (ms).
    next: [u64; 2],
    /// Bytes hashed lately by order, halved every [`HALF_MS`].
    spent: [u64; 3],
    halved_ms: u64,
}

impl Plan {
    /// The order to serve at `now_ms`, of those that have textures (`have`);
    /// `None` if none has.
    pub(crate) fn pick(&mut self, now_ms: u64, have: [bool; 3]) -> Option<Tier> {
        if self.halved_ms == 0 || now_ms > self.halved_ms + 64 * HALF_MS {
            if self.halved_ms != 0 {
                self.spent = [0; 3];
            }
            self.halved_ms = now_ms.max(1);
        }
        while now_ms >= self.halved_ms + HALF_MS {
            self.spent = self.spent.map(|s| s / 2);
            self.halved_ms += HALF_MS;
        }
        let all: u64 = self.spent.iter().sum();
        if have[2] && all > 0 && self.spent[2] * 4 < all * REST_QUARTERS {
            return Some(Tier::Rest);
        }
        if have[0] && now_ms >= self.next[0] {
            return Some(Tier::Offenders);
        }
        if have[1] && now_ms >= self.next[1] {
            return Some(Tier::Recent);
        }
        if have[2] {
            return Some(Tier::Rest);
        }
        None
    }

    /// `bytes` were hashed for `tier`.
    pub(crate) fn spent(&mut self, tier: Tier, bytes: u64) {
        self.spent[tier as usize] = self.spent[tier as usize].saturating_add(bytes);
    }

    /// A round of `tier` ended at `now_ms`.
    pub(crate) fn round_done(&mut self, tier: Tier, now_ms: u64) {
        match tier {
            Tier::Offenders => self.next[0] = now_ms + OFFENDERS_EVERY_MS,
            Tier::Recent => self.next[1] = now_ms + RECENT_EVERY_MS,
            Tier::Rest => {}
        }
    }
}

/// Marks carried at most from frame to frame: past them the last in the
/// order are dropped (the writes and the hashing find them again).
const CARRY_MOST: usize = 1 << 15;
/// Marks a pass goes through at most (those that make no look due cost
/// next to nothing, but not nothing).
const SERVE_VISITS: usize = 4096;

/// The marks of a heap carried from frame to frame (tuning round of
/// 2026-12-13): one a slot, served in order at most so many looks and bytes
/// a frame ([`Spread::serve`]), so that a burst of them (the cleaner's
/// round over textures the title rewrote, a streaming burst) is spread over
/// frames instead of bunching into one.
#[derive(Debug, Default)]
pub(crate) struct Spread {
    marks: Vec<super::Mark>,
    by_key: std::collections::HashMap<super::Key, usize>,
}

impl Spread {
    pub(crate) fn len(&self) -> usize {
        self.marks.len()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.marks.is_empty()
    }

    /// New marks: one a slot, its newest registration's memory and record,
    /// the soonest due, an offender if either was, its oldest order.
    pub(crate) fn add(&mut self, fresh: Vec<super::Mark>) {
        for m in fresh {
            match self.by_key.get(&m.key) {
                Some(&i) => {
                    let old = self.marks[i];
                    self.marks[i] = super::Mark {
                        after: old.after.min(m.after),
                        offender: old.offender || m.offender,
                        seq: old.seq.min(m.seq),
                        // (A write's mark before the cleaner's.)
                        source: if old.source == super::Source::Cleaner { m.source } else { old.source },
                        ..m
                    };
                }
                None => {
                    self.by_key.insert(m.key, self.marks.len());
                    self.marks.push(m);
                }
            }
        }
    }

    /// The order served: repeat offenders, then writes' marks, then the
    /// cleaner's; the oldest first in each.
    fn order(m: &super::Mark) -> (bool, bool, u64) {
        (!m.offender, m.source == super::Source::Cleaner, m.seq)
    }

    /// Serves the marks in order: `apply` makes one's look due and says
    /// whether it did (a slot that holds another record, or is due already,
    /// costs nothing). At most `most` looks, of at most `bytes` (at least one
    /// look, whatever its size); the rest are kept for the next frame.
    /// Returns the looks made due and the marks left.
    pub(crate) fn serve(&mut self, most: usize, bytes: u64, mut apply: impl FnMut(&super::Mark) -> bool) -> (usize, usize) {
        self.marks.sort_unstable_by_key(Self::order);
        let (mut made, mut spent, mut taken) = (0usize, 0u64, 0usize);
        for m in &self.marks {
            if made >= most || taken >= SERVE_VISITS || (made > 0 && spent.saturating_add(m.len) > bytes) {
                break;
            }
            taken += 1;
            if apply(m) {
                made += 1;
                spent = spent.saturating_add(m.len);
            }
        }
        self.marks.drain(..taken);
        self.marks.truncate(CARRY_MOST);
        self.by_key = self.marks.iter().enumerate().map(|(i, m)| (m.key, i)).collect();
        (made, self.marks.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mark(slot: u32, len: u64, source: super::super::Source, offender: bool, seq: u64) -> super::super::Mark {
        super::super::Mark {
            key: (1, slot),
            record: 1,
            source,
            after: 0,
            at: 0x1000 * u64::from(slot),
            len,
            print: 1,
            uploaded: 1,
            offender,
            seq,
        }
    }

    /// At most so many looks and bytes a frame, offenders first, then the
    /// writes', then the cleaner's, the oldest first; one a slot; what is
    /// left is served in the frames after.
    #[test]
    fn marks_are_spread_over_frames_in_order() {
        use super::super::Source::{Cleaner, Ds, Guard};
        let mut s = Spread::default();
        s.add(vec![mark(1, 1 << 20, Cleaner, false, 1), mark(2, 1 << 20, Ds, false, 5), mark(3, 1 << 20, Cleaner, true, 9)]);
        s.add(vec![mark(4, 1 << 20, Guard, false, 2), mark(1, 1 << 20, Ds, false, 7)]);
        assert_eq!(s.len(), 4, "one a slot");
        let mut order = Vec::new();
        // 2 MB a frame: two looks.
        let (made, left) = s.serve(32, 2 << 20, |m| {
            order.push(m.key.1);
            true
        });
        assert_eq!((made, left), (2, 2));
        // The offender, then the oldest write's (slot 1, now a DirectStorage
        // mark with the cleaner's older order).
        assert_eq!(order, [3, 1]);
        order.clear();
        let (made, left) = s.serve(1, 64 << 20, |m| {
            order.push(m.key.1);
            true
        });
        assert_eq!((made, left, order.clone()), (1, 1, vec![4]));
        // Those that make no look due cost nothing.
        s.add(vec![mark(5, 1 << 20, Ds, false, 10), mark(6, 1 << 20, Ds, false, 11)]);
        order.clear();
        let (made, left) = s.serve(1, 64 << 20, |m| {
            order.push(m.key.1);
            m.key.1 != 2
        });
        assert_eq!((made, left, order), (1, 1, vec![2, 5]));
        // One look whatever its size.
        let mut big = Spread::default();
        big.add(vec![mark(7, 64 << 20, Ds, false, 1), mark(8, 1, Ds, false, 2)]);
        assert_eq!(big.serve(32, 4 << 20, |_| true), (1, 1));
    }

    /// The bucket fills at the rate, holds 50 ms of it, and says how long
    /// to wait for what it lacks.
    #[test]
    fn the_budget_keeps_the_rate() {
        // 400 MB/s: 400 bytes a µs (as MiB: 419.43).
        let mut b = Budget::new(400 << 20, 0);
        let rate = 400u64 << 20;
        assert_eq!(b.take(48 << 10, 0), Some((48u64 << 10) * 1_000_000 / rate + 1), "empty at the start");
        // 10 ms later: 4.19 MB in it.
        assert_eq!(b.take(4 << 20, 10_000), None);
        assert!(b.take(1 << 20, 10_000).is_some());
        // A second later: full at 50 ms of the rate, not a second's.
        assert_eq!(b.take(rate / 20, 1_010_000), None);
        assert!(b.take(1, 1_010_000).is_some());
        // Over a simulated second the bytes taken are the rate's.
        let mut b = Budget::new(rate, 0);
        let (mut now, mut taken) = (0u64, 0u64);
        while now < 1_000_000 {
            match b.take(48 << 10, now) {
                None => taken += 48 << 10,
                Some(wait) => now += wait,
            }
        }
        let off = taken.abs_diff(rate);
        assert!(off <= 64 << 10, "{taken} against {rate}");
        // At least 1 MB/s whatever is asked.
        let mut slow = Budget::new(0, 0);
        assert_eq!(slow.take(1 << 20, 1_000_000), None);
    }

    /// The offenders come first when due, then the recent ones, then the
    /// rest; a round's end puts the next off; the rest keeps a quarter.
    #[test]
    fn the_plan_serves_offenders_recent_then_the_rest() {
        let mut p = Plan::default();
        let all = [true; 3];
        assert_eq!(p.pick(0, [false; 3]), None);
        assert_eq!(p.pick(0, all), Some(Tier::Offenders));
        p.spent(Tier::Offenders, 100);
        p.spent(Tier::Rest, 100);
        p.round_done(Tier::Offenders, 0);
        assert_eq!(p.pick(10, all), Some(Tier::Recent));
        p.spent(Tier::Recent, 100);
        p.round_done(Tier::Recent, 10);
        assert_eq!(p.pick(20, all), Some(Tier::Rest), "neither is due");
        assert_eq!(p.pick(OFFENDERS_EVERY_MS, all), Some(Tier::Offenders));
        assert_eq!(p.pick(OFFENDERS_EVERY_MS, [false, true, true]), Some(Tier::Rest), "no offenders; the recent ones not due");
        // The offenders took nearly everything lately: the rest goes first.
        p.spent(Tier::Offenders, 10_000);
        assert_eq!(p.pick(OFFENDERS_EVERY_MS, all), Some(Tier::Rest));
        p.spent(Tier::Rest, 5_000);
        assert_eq!(p.pick(OFFENDERS_EVERY_MS, all), Some(Tier::Offenders));
        // Nothing but offenders: they are served whatever their share.
        assert_eq!(p.pick(OFFENDERS_EVERY_MS, [true, false, false]), Some(Tier::Offenders));
        // What was spent fades.
        let mut q = Plan::default();
        q.spent(Tier::Offenders, 1 << 20);
        q.pick(1, all);
        q.pick(1 + 10 * HALF_MS, all);
        assert_eq!(q.spent[0], (1 << 20) >> 10);
    }
}
