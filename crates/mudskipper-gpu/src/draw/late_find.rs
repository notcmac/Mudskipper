//! Textures picked by index found changed late (2026-12-13): a look at
//! their bytes ([`super::RECHECK_FRAMES`]) found the memory changed 56 or
//! more frames after the upload, or past the schedule. Until that look the
//! slot showed what the memory held at the upload: in a drive of
//! 2026-12-13 street lights were blue for a while, then their own texture.
//! The warning of every look that found a change is capped (the first 200,
//! then every 1000th); these late ones are each logged (at most
//! [`LATE_PER_SECOND`] a second, the rest counted), with the texture's shape
//! and how long its slot may have shown the old bytes.
//!
//! And the slots kept on being looked at past the schedule
//! ([`super::UNSTEADY`]): at most [`super::UNSTEADY_MOST`], which every drive
//! filled (no slot ever left, even when a slot came to hold another
//! texture), so a slot found changed later was never kept. With
//! `MUD_UNSTEADY_RING` (on; `0` or `off`: off, as before) the least
//! recently changed slot makes room for the new one ([`Unsteady`]).

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};

use super::RECHECK_FRAMES;

/// Frames after the upload from which a look's find counts as late: the
/// third look's (4 + 12 + 40).
pub(super) const LATE_FRAMES: u64 = RECHECK_FRAMES[0] + RECHECK_FRAMES[1] + RECHECK_FRAMES[2];

/// The most late finds logged in a second; the others are counted and said
/// on the next line logged and on the ten-second line.
pub(super) const LATE_PER_SECOND: u32 = 20;

/// Which look found the texture changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Check {
    /// The schedule's look of that number (0: the first, 4 frames after the
    /// upload or 1 for a slot found changed before).
    Step(usize),
    /// A look past the schedule, of a slot kept in [`super::UNSTEADY`].
    Unsteady,
}

impl Check {
    pub(super) fn text(self) -> String {
        match self {
            Check::Step(k) => format!("schedule step {} of {} (+{} frames)", k + 1, RECHECK_FRAMES.len(), RECHECK_FRAMES[k]),
            Check::Unsteady => {
                format!("past the schedule (UNSTEADY, every {} frames)", RECHECK_FRAMES[RECHECK_FRAMES.len() - 1])
            }
        }
    }
}

/// A late find: the look that made it and the frames the slot showed the
/// memory's earlier bytes, at least and at most (the memory changed after
/// the look before, which came no earlier than the schedule says, and at
/// most one wait before this one).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Late {
    pub(super) check: Check,
    pub(super) stale: (u64, u64),
}

/// Whether a look at schedule step `looks` (as the texture queue notes it)
/// that found the texture changed `after_upload` frames after its upload is
/// late (`Some`), and what is known of it. Pure.
pub(super) fn late(looks: u8, after_upload: u64) -> Option<Late> {
    let n = RECHECK_FRAMES.len();
    let k = usize::from(looks).min(n - 1);
    // (As the pass counts a look past the schedule: the last step's on.)
    let past = k + 1 >= n;
    if after_upload < LATE_FRAMES && !past {
        return None;
    }
    let last = RECHECK_FRAMES[n - 1];
    // The looks before this one came at least this long after the upload.
    let before: u64 = RECHECK_FRAMES[..k].iter().sum();
    // (A slot kept looks at the last step's wait again and again: one more
    // such wait than the schedule's last look is one of those.)
    let unsteady = past && after_upload >= before + RECHECK_FRAMES[k] + last;
    let (check, least, most) = if unsteady {
        (Check::Unsteady, last, after_upload)
    } else {
        (Check::Step(k), if k == 0 { 1 } else { RECHECK_FRAMES[k] }, after_upload.saturating_sub(before))
    };
    Some(Late { check, stale: (least.min(most), most) })
}

/// At most [`LATE_PER_SECOND`] lines a second: whether a line is logged
/// now, and the lines dropped since the last one logged.
#[derive(Debug, Default)]
pub(super) struct Limit {
    second: u64,
    in_second: u32,
    dropped: u64,
}

impl Limit {
    /// A late find at `now_ms`: `Some(dropped since the last logged)` to log
    /// it, `None` when the second's lines are used up (counted). Pure.
    pub(super) fn admit(&mut self, now_ms: u64, per_second: u32) -> Option<u64> {
        let second = now_ms / 1000;
        if second != self.second {
            (self.second, self.in_second) = (second, 0);
        }
        if self.in_second >= per_second {
            self.dropped += 1;
            return None;
        }
        self.in_second += 1;
        Some(std::mem::take(&mut self.dropped))
    }
}

static LIMIT: std::sync::Mutex<Limit> = std::sync::Mutex::new(Limit { second: 0, in_second: 0, dropped: 0 });

/// Since the start: late finds, of them logged, dropped by [`LIMIT`].
static LATE: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// What is known of a texture a look found changed, for [`found_changed`].
pub(super) struct What {
    /// Its title view's resource description, if a placed texture's.
    pub(super) view: Option<[u32; 14]>,
    /// Width, height, format and levels, if a texture object's (one the
    /// runtime's create call made, whose memory the title fills; the
    /// `format=not` of the first lines, 2026-12-13).
    pub(super) object: Option<[u32; 4]>,
    /// Whether it is kept in [`super::UNSTEADY`].
    pub(super) kept: bool,
    /// What made the look, if a mark of the texture cleaner's did
    /// (`MUD_TEX_CLEANER`; else the byte schedule's).
    pub(super) found_by: Option<crate::texclean::Source>,
}

/// Of the looks a mark of the texture cleaner made (`MUD_TEX_CLEANER`), those
/// that found the texture changed (uploaded again at once): since the start,
/// of them logged (`MARKED FIND`), not logged (over [`MARKED_PER_SECOND`]).
/// Not late finds of the schedule (tuning round of 2026-12-13: counted as
/// such, a drive had 4,352 "late finds" against 208 the drive before).
pub(super) static MARKED: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// The most `MARKED FIND` lines a second.
const MARKED_PER_SECOND: u32 = 5;

static MARKED_LIMIT: std::sync::Mutex<Limit> = std::sync::Mutex::new(Limit { second: 0, in_second: 0, dropped: 0 });

/// The kind, format, size and levels of what `what` tells.
fn shape(what: &What) -> (&'static str, String, String, u32) {
    match (&what.view, &what.object) {
        (Some(r), _) => {
            let (w, h, d) = (u64::from(r[4]) | u64::from(r[5]) << 32, r[6], r[7] & 0xffff);
            let size = if r[0] == 4 || d > 1 { format!("{w}x{h}x{d}") } else { format!("{w}x{h}") };
            ("placed texture", crate::reads::format_name(r[8]), size, r[7] >> 16)
        }
        (None, Some([w, h, format, levels])) => ("texture object", crate::reads::format_name(*format), format!("{w}x{h}"), *levels),
        (None, None) => ("other view", "not known".to_owned(), String::new(), 0),
    }
}

/// Slot `index` of the host heap, at memory `at` of `len` bytes, was found
/// changed `after_upload` frames after its upload by a look at schedule
/// step `looks`. Logged if late ([`late`]), at most [`LATE_PER_SECOND`] a
/// second, with what wrote its memory since the upload (`writer=`,
/// `crate::texclean`; counted for each late find, logged or not). A look a
/// mark of the texture cleaner made is said apart ([`MARKED`]).
pub(super) fn found_changed(index: u32, at: u64, len: u64, looks: u8, after_upload: u64, what: &What) {
    if let Some(by) = what.found_by {
        marked_find(index, at, len, after_upload, what, by);
        return;
    }
    let Some(found) = late(looks, after_upload) else { return };
    LATE[0].fetch_add(1, Ordering::Relaxed);
    let writer = crate::texclean::late_writer(at, len, after_upload, true);
    let Some(dropped) = LIMIT.lock().unwrap_or_else(|e| e.into_inner()).admit(crate::host::now_ms(), LATE_PER_SECOND) else {
        LATE[2].fetch_add(1, Ordering::Relaxed);
        return;
    };
    LATE[1].fetch_add(1, Ordering::Relaxed);
    let (kind, format, size, levels) = shape(what);
    tracing::warn!(
        slot = index,
        address = format_args!("{at:#x}"),
        bytes = len,
        kind = %kind,
        format = %format,
        size = %size,
        levels,
        frames_after_upload = after_upload,
        stale_frames = format_args!("{}..{}", found.stale.0, found.stale.1),
        check = %found.check.text(),
        found_by = %crate::texclean::found_by_text(None),
        writer = %writer,
        kept_unsteady = what.kept,
        dropped_before = dropped,
        "LATE FIND: a texture picked by index was found changed long after its upload (its slot showed the memory's earlier \
         bytes for stale_frames frames, by the schedule's count; whether shaders read the slot meanwhile is not known: they \
         pick it by index; writer: what wrote its memory since the upload, by 64 KiB)"
    );
}

/// [`found_changed`] of a look a mark of the texture cleaner made (`by`):
/// counted in [`MARKED`], at most [`MARKED_PER_SECOND`] lines a second.
fn marked_find(index: u32, at: u64, len: u64, after_upload: u64, what: &What, by: crate::texclean::Source) {
    MARKED[0].fetch_add(1, Ordering::Relaxed);
    let Some(dropped) = MARKED_LIMIT.lock().unwrap_or_else(|e| e.into_inner()).admit(crate::host::now_ms(), MARKED_PER_SECOND)
    else {
        MARKED[2].fetch_add(1, Ordering::Relaxed);
        return;
    };
    MARKED[1].fetch_add(1, Ordering::Relaxed);
    let writer = crate::texclean::late_writer(at, len, after_upload, false);
    let (kind, format, size, levels) = shape(what);
    tracing::info!(
        slot = index,
        address = format_args!("{at:#x}"),
        bytes = len,
        kind = %kind,
        format = %format,
        size = %size,
        levels,
        frames_after_upload = after_upload,
        found_by = %crate::texclean::found_by_text(Some(by)),
        writer = %writer,
        dropped_before = dropped,
        "MARKED FIND: a look a mark of the texture cleaner made found a texture picked by index changed (uploaded again now; \
         not a late find of the schedule)"
    );
}

/// The slots kept on being looked at past the schedule (by host heap and
/// slot), at most `most`, each with the order of its last finding: with
/// `ring` the least recently found changed makes room for a new one, else
/// a new one is refused once full (as before 2026-12-13).
#[derive(Debug)]
pub(super) struct Unsteady {
    at: HashMap<(usize, u32), u64>,
    order: BTreeMap<u64, (usize, u32)>,
    next: u64,
    most: usize,
    ring: bool,
    /// Since the start: slots dropped for new ones, new ones refused.
    pub(super) dropped: u64,
    pub(super) refused: u64,
}

impl Unsteady {
    pub(super) fn new(most: usize, ring: bool) -> Self {
        Self { at: HashMap::new(), order: BTreeMap::new(), next: 0, most, ring, dropped: 0, refused: 0 }
    }

    pub(super) fn contains(&self, key: &(usize, u32)) -> bool {
        self.at.contains_key(key)
    }

    pub(super) fn len(&self) -> usize {
        self.at.len()
    }

    /// Slot `key` was found changed: kept (the most recent with the ring).
    /// Whether it is kept now.
    pub(super) fn changed(&mut self, key: (usize, u32)) -> bool {
        if let Some(seq) = self.at.get_mut(&key) {
            if self.ring {
                self.order.remove(seq);
                *seq = self.next;
                self.order.insert(self.next, key);
                self.next += 1;
            }
            return true;
        }
        if self.at.len() >= self.most {
            if !self.ring {
                self.refused += 1;
                return false;
            }
            if let Some((_, old)) = self.order.pop_first() {
                self.at.remove(&old);
                self.dropped += 1;
            }
        }
        self.at.insert(key, self.next);
        self.order.insert(self.next, key);
        self.next += 1;
        true
    }
}

/// Whether [`Unsteady`] drops its least recently changed slot for a new one
/// once full (`MUD_UNSTEADY_RING`; on; `0` or `off`: a new one is refused,
/// as before). Bookkeeping alone: as many slots are kept either way (so as
/// many looks a frame at most), and which ones is the recent ones' instead
/// of the first 4,096 of the run, many of whose slots hold other textures
/// by then.
pub(super) fn unsteady_ring() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::switch::on_unless_off(std::env::var("MUD_UNSTEADY_RING").ok().as_deref()))
}

/// Every ten seconds at most (from the frame-rate line): the slots kept,
/// dropped and refused in [`super::UNSTEADY`] since the line before, and
/// the late finds.
pub(super) fn ten_second_line() {
    static LAST: AtomicU64 = AtomicU64::new(0);
    static BEFORE: std::sync::Mutex<[u64; 7]> = std::sync::Mutex::new([0; 7]);
    let now = crate::host::now_ms();
    let last = LAST.load(Ordering::Relaxed);
    if now < last + 10_000 || LAST.compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed).is_err() {
        return;
    }
    let (kept, dropped, refused) = {
        let set = super::UNSTEADY.lock().unwrap_or_else(|e| e.into_inner());
        (set.len(), set.dropped, set.refused)
    };
    let late = LATE.each_ref().map(|n| n.load(Ordering::Relaxed));
    let marked = MARKED.each_ref().map(|n| n.load(Ordering::Relaxed));
    let now_all = [dropped, refused, late[0], late[1], late[2], marked[0], marked[1]];
    let was = std::mem::replace(&mut *BEFORE.lock().unwrap_or_else(|e| e.into_inner()), now_all);
    let d: [u64; 7] = std::array::from_fn(|i| now_all[i].saturating_sub(was[i]));
    if d.iter().all(|&n| n == 0) {
        return;
    }
    tracing::info!(
        "textures picked by index kept on being looked at past the schedule (MUD_UNSTEADY_RING={}): {kept} of {} slots kept; since \
         the line before {} least recently changed dropped for new ones, {} new ones refused (full); late finds (changed {} or more \
         frames after the upload, or past the schedule) {}, of them {} logged as LATE FIND and {} not (over {} a second); found \
         changed by looks the texture cleaner's marks made (MUD_TEX_CLEANER; not late finds) {}, of them {} logged as MARKED \
         FIND; since the start {dropped} dropped, {refused} refused, {} late finds",
        u8::from(unsteady_ring()),
        super::UNSTEADY_MOST,
        d[0],
        d[1],
        LATE_FRAMES,
        d[2],
        d[3],
        d[4],
        LATE_PER_SECOND,
        d[5],
        d[6],
        late[0],
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Finds before the third look's frames are not late; from them on, or
    /// at the schedule's last step and past it, they are.
    #[test]
    fn late_finds_are_those_from_the_third_look_on() {
        assert_eq!(LATE_FRAMES, 56);
        assert_eq!(late(0, 4), None);
        assert_eq!(late(1, 16), None);
        assert_eq!(late(0, 55), None, "a first look that came late, still under 56");
        assert_eq!(late(2, 56), Some(Late { check: Check::Step(2), stale: (40, 40) }));
        assert_eq!(late(0, 60), Some(Late { check: Check::Step(0), stale: (1, 60) }), "a first look 60 frames late");
        assert_eq!(late(3, 179), Some(Late { check: Check::Step(3), stale: (120, 123) }));
        // The schedule's last look, a little late.
        assert_eq!(late(4, 580), Some(Late { check: Check::Step(4), stale: (400, 404) }));
        // A slot kept: one more wait of 400 at least.
        assert_eq!(late(4, 976), Some(Late { check: Check::Unsteady, stale: (400, 976) }));
        assert_eq!(late(9, 2000).map(|l| l.check), Some(Check::Unsteady), "looks past the schedule count as its last");
        assert_eq!(Check::Step(2).text(), "schedule step 3 of 5 (+40 frames)");
        assert_eq!(Check::Unsteady.text(), "past the schedule (UNSTEADY, every 400 frames)");
    }

    /// At most so many lines a second; those over are counted and said on
    /// the next line logged.
    #[test]
    fn late_lines_are_limited_a_second() {
        let mut limit = Limit::default();
        for i in 0..3 {
            assert_eq!(limit.admit(5_000 + i, 3), Some(0));
        }
        assert_eq!(limit.admit(5_100, 3), None);
        assert_eq!(limit.admit(5_999, 3), None);
        assert_eq!(limit.admit(6_000, 3), Some(2), "a new second, the two dropped said");
        assert_eq!(limit.admit(6_001, 3), Some(0));
    }

    /// With the ring the least recently changed slot makes room; without it
    /// a new one is refused once full, as before.
    #[test]
    fn the_ring_drops_the_least_recently_changed() {
        let mut ring = Unsteady::new(3, true);
        for slot in 0..3 {
            assert!(ring.changed((1, slot)));
        }
        // Slot 0 found changed again: now the most recent.
        assert!(ring.changed((1, 0)));
        assert_eq!(ring.len(), 3);
        assert!(ring.changed((1, 7)));
        assert!(!ring.contains(&(1, 1)), "the least recently changed went");
        assert!(ring.contains(&(1, 0)) && ring.contains(&(1, 2)) && ring.contains(&(1, 7)));
        assert!(ring.changed((2, 9)));
        assert!(!ring.contains(&(1, 2)));
        assert_eq!((ring.len(), ring.dropped, ring.refused), (3, 2, 0));
        assert_eq!(ring.order.len(), ring.at.len(), "one place in the order each");

        let mut full = Unsteady::new(2, false);
        assert!(full.changed((1, 0)));
        assert!(full.changed((1, 1)));
        assert!(!full.changed((1, 2)), "refused once full");
        assert!(full.changed((1, 0)), "one kept stays kept");
        assert!(full.contains(&(1, 0)) && full.contains(&(1, 1)) && !full.contains(&(1, 2)));
        assert_eq!((full.len(), full.dropped, full.refused), (2, 0, 1));
    }
}
