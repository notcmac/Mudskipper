//! The textures picked by index the cleaner knows (2026-12-13): each slot's
//! last whole upload (its memory, the fingerprint of it then, the record the
//! slot held), found by its memory through 64 KiB units ([`Registry::mark_range`]),
//! and walked by the cleaner in three orders ([`Registry::batch`]). Pure: no
//! host heap, no title memory read, so it is tested as it is.
//!
//! Since the tuning round of 2026-12-13 (the drive of 22:18) it is the
//! cleaner's thread's alone: the texture pass and the writers send it what
//! they know (`super::Msg`), and it hands the pass its marks. In that drive
//! it sat under a lock the pass took for each upload, and the pass waited up
//! to 5.2 ms for it (15-24 ms a second in all) behind a thread below normal
//! priority.

use std::collections::{BTreeMap, HashMap};

/// A slot: its host heap (the address, never followed here) and its index.
pub(crate) type Key = (usize, u32);

/// What marked a texture dirty.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Source {
    Ds = 0,
    File,
    Guard,
    Copy,
    Back,
    Cleaner,
}

pub(crate) const SOURCES: usize = 6;
pub(crate) const SOURCE_NAMES: [&str; SOURCES] = ["ds", "file", "guard", "copy", "back", "cleaner"];

/// The unit memory is found by: 64 KiB.
const SHIFT: u32 = 16;
/// The most units one texture is found by (256 MiB); past them a write is
/// not matched to it (the cleaner still hashes it).
const MOST_UNITS: u64 = 4096;
/// Textures counted as recently uploaded: for this long.
pub(crate) const RECENT_MS: u64 = 10_000;
/// And at most so many.
const RECENT_MOST: usize = 16_384;
/// Textures found changed kept as repeat offenders: for this long since
/// the last time.
pub(crate) const OFFENDER_MS: u64 = 60_000;
/// And at most so many (the least recently found changed make room).
const OFFENDERS_MOST: usize = 4096;
/// A texture marked is not hashed again by the cleaner for this many frames
/// (the pass looks at it meanwhile).
const MARKED_REST_FRAMES: u64 = 8;
/// Marks waiting for the pass at most: past them the oldest are dropped
/// (writes and hashing find those again).
const MARKS_MOST: usize = 1 << 16;

#[derive(Clone, Copy, Debug)]
struct Entry {
    key: Key,
    record: u64,
    at: u64,
    len: u64,
    print: u64,
    uploaded: u64,
    uploaded_ms: u64,
    /// This registration's number (a reused place has another).
    serial: u64,
    /// Times found changed, and the order of the last (0: never).
    offences: u32,
    offence_seq: u64,
    offence_ms: u64,
    /// The order of its upload among the recent ones.
    recent_seq: u64,
    /// The frame it was last marked in (0: never).
    marked_frame: u64,
}

/// A mark for the pass: make the slot's look due `after` frames from now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Mark {
    pub(crate) key: Key,
    pub(crate) record: u64,
    pub(crate) source: Source,
    pub(crate) after: u64,
    /// The memory and fingerprint of the upload (for a slot no longer in
    /// the pass's queue, put back as one to look at).
    pub(crate) at: u64,
    pub(crate) len: u64,
    pub(crate) print: u64,
    pub(crate) uploaded: u64,
    /// Found changed before (the pass serves those first).
    pub(crate) offender: bool,
    /// The order it was made in (the pass serves the oldest first).
    pub(crate) seq: u64,
}

/// What the cleaner hashes of a texture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Snap {
    pub(crate) place: u32,
    pub(crate) serial: u64,
    pub(crate) at: u64,
    pub(crate) len: u64,
    pub(crate) print: u64,
}

/// The cleaner's orders: repeat offenders, recently uploaded, the rest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tier {
    Offenders = 0,
    Recent,
    Rest,
}

#[derive(Default)]
pub(crate) struct Registry {
    entries: Vec<Option<Entry>>,
    free: Vec<u32>,
    by_key: HashMap<Key, u32>,
    by_unit: HashMap<u64, Vec<u32>>,
    next_serial: u64,
    next_seq: u64,
    recent: BTreeMap<u64, u32>,
    offenders: BTreeMap<u64, u32>,
    marks: Vec<Mark>,
    /// Marks dropped for want of room ([`MARKS_MOST`]), since the start.
    pub(crate) marks_dropped: u64,
    /// The lowest start and highest end ever registered.
    pub(crate) bounds: (u64, u64),
}

fn units(at: u64, len: u64) -> std::ops::RangeInclusive<u64> {
    let first = at >> SHIFT;
    let last = at.saturating_add(len.max(1) - 1) >> SHIFT;
    first..=last.min(first + MOST_UNITS - 1)
}

impl Registry {
    pub(crate) fn len(&self) -> usize {
        self.by_key.len()
    }

    pub(crate) fn offenders(&self) -> usize {
        self.offenders.len()
    }

    pub(crate) fn recent(&self) -> usize {
        self.recent.len()
    }

    /// Slot `key`, holding record `record`, was uploaded whole from
    /// `[at, at + len)` with fingerprint `print` in `frame`: known from now
    /// on as that (what was known of the slot before is replaced; its
    /// offences are kept if the memory is the same).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn upload(&mut self, key: Key, record: u64, at: u64, len: u64, print: u64, frame: u64, now_ms: u64) {
        let mut kept = (0, 0, 0);
        if let Some(old) = self.remove(key)
            && old.at == at
            && old.len == len
        {
            kept = (old.offences, old.offence_seq, old.offence_ms);
        }
        if len == 0 || at == 0 {
            return;
        }
        let place = self.free.pop().unwrap_or_else(|| {
            self.entries.push(None);
            (self.entries.len() - 1) as u32
        });
        self.next_serial += 1;
        self.next_seq += 1;
        let entry = Entry {
            key,
            record,
            at,
            len,
            print,
            uploaded: frame,
            uploaded_ms: now_ms,
            serial: self.next_serial,
            offences: kept.0,
            offence_seq: kept.1,
            offence_ms: kept.2,
            recent_seq: self.next_seq,
            marked_frame: 0,
        };
        if entry.offence_seq != 0 {
            self.offenders.insert(entry.offence_seq, place);
        }
        self.entries[place as usize] = Some(entry);
        self.by_key.insert(key, place);
        for unit in units(at, len) {
            self.by_unit.entry(unit).or_default().push(place);
        }
        self.recent.insert(entry.recent_seq, place);
        while self.recent.len() > RECENT_MOST {
            self.recent.pop_first();
        }
        let (low, high) = if self.bounds == (0, 0) { (u64::MAX, 0) } else { self.bounds };
        self.bounds = (low.min(at), high.max(at.saturating_add(len)));
    }

    /// Slot `key` is not known any more.
    pub(crate) fn forget(&mut self, key: Key) {
        let _ = self.remove(key);
    }

    fn remove(&mut self, key: Key) -> Option<Entry> {
        let place = self.by_key.remove(&key)?;
        let entry = self.entries[place as usize].take()?;
        for unit in units(entry.at, entry.len) {
            if let Some(places) = self.by_unit.get_mut(&unit) {
                if let Some(i) = places.iter().position(|&p| p == place) {
                    places.swap_remove(i);
                }
                if places.is_empty() {
                    self.by_unit.remove(&unit);
                }
            }
        }
        self.recent.remove(&entry.recent_seq);
        if entry.offence_seq != 0 {
            self.offenders.remove(&entry.offence_seq);
        }
        self.free.push(place);
        Some(entry)
    }

    fn push(&mut self, place: u32, source: Source, after: u64, frame: u64) {
        let Some(e) = self.entries[place as usize].as_mut() else { return };
        e.marked_frame = frame.max(1);
        self.next_seq += 1;
        self.marks.push(Mark {
            key: e.key,
            record: e.record,
            source,
            after,
            at: e.at,
            len: e.len,
            print: e.print,
            uploaded: e.uploaded,
            offender: e.offences > 0,
            seq: self.next_seq,
        });
        if self.marks.len() > MARKS_MOST {
            let over = self.marks.len() - MARKS_MOST;
            self.marks.drain(..over);
            self.marks_dropped += over as u64;
        }
    }

    /// Memory `[start, end)` was written by `source` in `frame`: every
    /// texture known there is marked, due `after` frames on. How many.
    pub(crate) fn mark_range(&mut self, start: u64, end: u64, source: Source, after: u64, frame: u64) -> usize {
        if end <= start || end <= self.bounds.0 || start >= self.bounds.1 {
            return 0;
        }
        let mut found = Vec::new();
        for unit in units(start, end - start) {
            let Some(places) = self.by_unit.get(&unit) else { continue };
            for &place in places {
                let Some(e) = &self.entries[place as usize] else { continue };
                if e.at < end && e.at.saturating_add(e.len) > start {
                    found.push(place);
                }
            }
        }
        // (A texture over several units is found once.)
        found.sort_unstable();
        found.dedup();
        for &place in &found {
            self.push(place, source, after, frame);
        }
        found.len()
    }

    /// The cleaner found the texture of `snap` changed: marked (and an
    /// offence), if it is still that registration and was not marked in the
    /// last few frames. Whether it was marked.
    pub(crate) fn mark_snap(&mut self, snap: &Snap, after: u64, frame: u64, now_ms: u64) -> bool {
        let Some(e) = self.entries.get(snap.place as usize).and_then(Option::as_ref) else { return false };
        if e.serial != snap.serial || resting(e, frame) {
            return false;
        }
        let key = e.key;
        self.offence(key, now_ms);
        self.push(snap.place, Source::Cleaner, after, frame);
        true
    }

    /// The marks made since the last call, for the pass.
    pub(crate) fn drain_marks(&mut self) -> Vec<Mark> {
        std::mem::take(&mut self.marks)
    }

    /// Slot `key`'s texture was found changed: one offence more. Kept among
    /// the offenders (the least recently found changed leave past
    /// [`OFFENDERS_MOST`]).
    pub(crate) fn offence(&mut self, key: Key, now_ms: u64) {
        let Some(&place) = self.by_key.get(&key) else { return };
        let Some(e) = self.entries[place as usize].as_mut() else { return };
        if e.offence_seq != 0 {
            self.offenders.remove(&e.offence_seq);
        }
        self.next_seq += 1;
        e.offences = e.offences.saturating_add(1);
        e.offence_seq = self.next_seq;
        e.offence_ms = now_ms;
        self.offenders.insert(e.offence_seq, place);
        while self.offenders.len() > OFFENDERS_MOST {
            if let Some((_, old)) = self.offenders.pop_first()
                && let Some(o) = self.entries[old as usize].as_mut()
            {
                o.offence_seq = 0;
            }
        }
    }

    /// The next textures for the cleaner of `tier`, at most `most`, from
    /// `cursor` on: the offenders and the recent ones the latest first
    /// (`cursor` an order number, below which they are taken; `u64::MAX` to
    /// start), the rest by place (`cursor` the place to start at). Those
    /// marked in the last few frames are passed over; offenders and recent
    /// ones past their time leave those lists. Returns them, the cursor to go
    /// on from, and whether the round is done.
    pub(crate) fn batch(&mut self, tier: Tier, cursor: u64, most: usize, frame: u64, now_ms: u64) -> (Vec<Snap>, u64, bool) {
        let mut out = Vec::new();
        let snap = |place: u32, e: &Entry| Snap { place, serial: e.serial, at: e.at, len: e.len, print: e.print };
        // (At most so many visited a call.)
        let visits = most.saturating_mul(16);
        match tier {
            Tier::Rest => {
                let mut place = cursor as usize;
                let end = place.saturating_add(visits).min(self.entries.len());
                while place < end && out.len() < most {
                    if let Some(e) = &self.entries[place]
                        && !resting(e, frame)
                    {
                        out.push(snap(place as u32, e));
                    }
                    place += 1;
                }
                let done = place >= self.entries.len();
                (out, if done { 0 } else { place as u64 }, done)
            }
            Tier::Recent | Tier::Offenders => {
                let offenders = tier == Tier::Offenders;
                let list = if offenders { &self.offenders } else { &self.recent };
                let mut gone = Vec::new();
                let mut next = cursor;
                let mut done = true;
                for (visited, (&seq, &place)) in list.range(..cursor).rev().enumerate() {
                    if out.len() >= most || visited >= visits {
                        done = false;
                        break;
                    }
                    next = seq;
                    let Some(e) = &self.entries[place as usize] else {
                        gone.push(seq);
                        continue;
                    };
                    let old = if offenders {
                        now_ms.saturating_sub(e.offence_ms) > OFFENDER_MS
                    } else {
                        now_ms.saturating_sub(e.uploaded_ms) > RECENT_MS
                    };
                    if old {
                        gone.push(seq);
                        continue;
                    }
                    if !resting(e, frame) {
                        out.push(snap(place, e));
                    }
                }
                for seq in gone {
                    if offenders {
                        if let Some(place) = self.offenders.remove(&seq)
                            && let Some(e) = self.entries[place as usize].as_mut()
                        {
                            e.offence_seq = 0;
                        }
                    } else {
                        self.recent.remove(&seq);
                    }
                }
                (out, if done { u64::MAX } else { next }, done)
            }
        }
    }
}

/// Whether `e` was marked in the last few frames.
fn resting(e: &Entry, frame: u64) -> bool {
    e.marked_frame != 0 && frame.saturating_sub(e.marked_frame) < MARKED_REST_FRAMES
}

#[cfg(test)]
mod tests {
    use super::*;

    const H: usize = 0x1000;

    fn registry() -> Registry {
        let mut r = Registry::default();
        // A 176 KiB texture at 0x18_0000_0000 (three units), a 44 KiB one in
        // the unit after it, two slots of one texture object at one address.
        r.upload((H, 1), 11, 0x18_0000_0000, 176 << 10, 0xA1, 100, 1_000);
        r.upload((H, 2), 12, 0x18_0003_0000, 44 << 10, 0xA2, 100, 1_000);
        r.upload((H, 3), 13, 0x18_0010_0000, 88 << 10, 0xA3, 100, 1_000);
        r.upload((H, 4), 14, 0x18_0010_0000, 88 << 10, 0xA3, 100, 1_000);
        r
    }

    fn keys(marks: &[Mark]) -> Vec<u32> {
        let mut k: Vec<u32> = marks.iter().map(|m| m.key.1).collect();
        k.sort_unstable();
        k
    }

    /// A write finds the textures whose memory it meets, once each, and no
    /// other.
    #[test]
    fn a_write_marks_the_textures_it_meets() {
        let mut r = registry();
        assert_eq!(r.len(), 4);
        // The last bytes of the first texture's middle unit.
        assert_eq!(r.mark_range(0x18_0001_FFF0, 0x18_0002_0000, Source::Ds, 0, 200), 1);
        // From the first texture's end into the second's start: the second;
        // over all three units of the first: found once.
        assert_eq!(r.mark_range(0x18_0002_C000, 0x18_0003_0010, Source::Ds, 0, 200), 1);
        assert_eq!(r.mark_range(0x18_0000_0000, 0x18_0003_0000, Source::Ds, 0, 200), 1);
        // Past the first texture's end in its last unit: not it.
        assert_eq!(r.mark_range(0x18_0002_C000, 0x18_0002_C010, Source::Guard, 2, 200), 0, "176 KiB ends at 0x2C000");
        // Both slots of the shared memory.
        assert_eq!(r.mark_range(0x18_0010_8000, 0x18_0010_9000, Source::Guard, 2, 200), 2);
        // Outside everything.
        assert_eq!(r.mark_range(0x10_0000_0000, 0x10_0001_0000, Source::Ds, 0, 200), 0);
        let marks = r.drain_marks();
        assert_eq!(keys(&marks), [1, 1, 2, 3, 4]);
        assert_eq!((marks[0].at, marks[0].print, marks[0].uploaded, marks[0].record), (0x18_0000_0000, 0xA1, 100, 11));
        assert!(marks.windows(2).all(|w| w[0].seq < w[1].seq), "in the order made");
        assert!(r.drain_marks().is_empty());
    }

    /// A new upload of a slot replaces what was known of it: its old memory
    /// finds it no more; a slot forgotten is found nowhere.
    #[test]
    fn an_upload_replaces_and_a_forget_removes() {
        let mut r = registry();
        r.upload((H, 1), 31, 0x20_0000_0000, 4096, 0xC1, 300, 2_000);
        assert_eq!(r.len(), 4);
        assert_eq!(r.mark_range(0x18_0000_0000, 0x18_0001_0000, Source::Ds, 0, 300), 0);
        assert_eq!(r.mark_range(0x20_0000_0000, 0x20_0000_0010, Source::Ds, 0, 300), 1);
        r.forget((H, 1));
        r.forget((H, 1));
        assert_eq!(r.len(), 3);
        assert_eq!(r.mark_range(0x20_0000_0000, 0x20_0000_0010, Source::Ds, 0, 300), 0);
        // The place is used again with a new registration number.
        r.upload((H, 9), 39, 0x30_0000_0000, 4096, 0xC9, 300, 2_000);
        assert_eq!(r.len(), 4);
        // Two slots of one unit: forgetting one leaves the other found.
        r.forget((H, 3));
        assert_eq!(r.mark_range(0x18_0010_0000, 0x18_0010_0001, Source::Ds, 0, 300), 1);
    }

    /// The cleaner's find marks a texture as the registration it hashed, an
    /// offence, and not again for a few frames; offenders' marks say so.
    #[test]
    fn a_cleaner_find_marks_once_and_makes_an_offender() {
        let mut r = registry();
        let (snaps, _, _) = r.batch(Tier::Rest, 0, 16, 200, 1_000);
        assert_eq!(snaps.len(), 4);
        let s = snaps[0];
        assert!(r.mark_snap(&s, 1, 200, 1_500));
        assert!(!r.mark_snap(&s, 1, 201, 1_500), "marked lately");
        assert_eq!(r.offenders(), 1);
        let marks = r.drain_marks();
        assert_eq!(marks.len(), 1);
        assert_eq!((marks[0].source, marks[0].offender), (Source::Cleaner, true));
        assert!(r.mark_snap(&s, 1, 200 + MARKED_REST_FRAMES, 1_600));
        // A registration since: the old snap marks nothing; offences stay
        // with the same memory.
        r.upload(marks[0].key, 41, s.at, s.len, 0xD1, 210, 1_700);
        assert!(!r.mark_snap(&s, 1, 300, 1_800));
        assert_eq!(r.offenders(), 1);
    }

    /// Offenders come latest first, then the recent uploads latest first, and
    /// the rest by place in rounds; those past their time leave, those
    /// marked lately rest.
    #[test]
    fn the_cleaner_walks_offenders_recent_and_the_rest_in_order() {
        let mut r = registry();
        r.upload((H, 5), 15, 0x18_0020_0000, 4096, 0xA5, 150, 5_000);
        // Offenders: 2, then 4 (the latest first).
        r.offence((H, 2), 5_100);
        r.offence((H, 4), 5_200);
        let (o, cursor, done) = r.batch(Tier::Offenders, u64::MAX, 1, 170, 5_300);
        assert_eq!((o.len(), done), (1, false));
        assert_eq!(o[0].print, 0xA3);
        let (o, _, done) = r.batch(Tier::Offenders, cursor, 8, 170, 5_300);
        assert_eq!((o.len(), done), (1, true));
        assert_eq!(o[0].print, 0xA2);
        // Recent: those uploaded in the last 10 s, the latest first: 5 alone
        // at 12,000 ms (the others were uploaded at 1,000).
        let (rec, _, done) = r.batch(Tier::Recent, u64::MAX, 8, 170, 12_000);
        assert!(done);
        assert_eq!(rec.iter().map(|s| s.print).collect::<Vec<_>>(), [0xA5]);
        assert_eq!(r.recent(), 1, "the old ones left the list");
        // The rest by place, in rounds.
        let (a, cursor, done) = r.batch(Tier::Rest, 0, 3, 170, 12_000);
        assert_eq!((a.len(), done), (3, false));
        let (b, cursor, done) = r.batch(Tier::Rest, cursor, 3, 170, 12_000);
        assert_eq!((b.len(), cursor, done), (2, 0, true));
        // An offender past its time leaves.
        let (o, _, _) = r.batch(Tier::Offenders, u64::MAX, 8, 170, 5_200 + OFFENDER_MS + 1);
        assert!(o.is_empty());
        assert_eq!(r.offenders(), 0);
        // Marked lately: passed over for a few frames.
        r.mark_range(0x18_0020_0000, 0x18_0020_0001, Source::Ds, 0, 171);
        assert_eq!(r.batch(Tier::Rest, 0, 16, 172, 12_000).0.len(), 4);
        assert_eq!(r.batch(Tier::Rest, 0, 16, 171 + MARKED_REST_FRAMES, 12_000).0.len(), 5);
    }

    /// Of the offenders the least recently found changed leave past the most;
    /// marks past their most drop the oldest.
    #[test]
    fn offenders_and_marks_are_bounded() {
        let mut r = Registry::default();
        for i in 0..(OFFENDERS_MOST as u32 + 10) {
            r.upload((H, i), u64::from(i), 0x40_0000_0000 + u64::from(i) * 0x10000, 4096, 1, 1, 1);
            r.offence((H, i), 2);
        }
        assert_eq!(r.offenders(), OFFENDERS_MOST);
        let (o, _, _) = r.batch(Tier::Offenders, u64::MAX, 1, 3, 3);
        assert_eq!(o[0].at, 0x40_0000_0000 + u64::from(OFFENDERS_MOST as u32 + 9) * 0x10000, "the latest first");
        let n = OFFENDERS_MOST as u64 + 10;
        for _ in 0..(MARKS_MOST as u64 / n + 2) {
            r.mark_range(0x40_0000_0000, 0x40_0000_0000 + n * 0x10000, Source::Ds, 0, 5);
        }
        assert!(r.marks_dropped > 0);
        assert_eq!(r.drain_marks().len(), MARKS_MOST);
    }
}
