//! The fed heap's large upload buffers kept and used again.
//!
//! `CMAC_FEED_KEEP_UPLOAD` here, on unless `0`; off, every such buffer is made for its one
//! copy and let go behind it, as before.
//!
//! A piece of more than 4 MiB (`crate::staging`, `ARENA_PIECE_MOST`; the frame heap's flip is
//! about 12 MiB) does not come from the 16 MiB arenas: it is an upload buffer of its own, made,
//! mapped and let go again every frame. Here up to [`MOST_COUNT`] of them, [`MOST_BYTES`] in
//! all, are kept, and the smallest one that holds the next piece is written again.
//!
//! **What would make a kept buffer wrong to use**: the card still reading it for the copy it was
//! written for. That is the arenas' own question, and it has the arenas' own answer
//! (`crate::staging`, `Usage::reusable`): a buffer is kept with the number of the submission
//! whose copies read it, and taken again only once a submission of that number or a later one
//! has finished (`crate::host::finished`). An early send (`Host::try_feed_early`) names the
//! number of the submission behind it, as it does for the arenas' pieces.
//!
//! **Where it is thrown away**: after [`IDLE_SWEEPS`] idle sweeps
//! (`crate::heapfeed::trim_uploads`; since 2026-12-28 only while the PC's memory is short,
//! [`holds_idle`]), and the smallest idle one where a new one has no room; both
//! through the release path every upload buffer goes. A buffer's old bytes never count: a piece
//! is written whole before its copy goes (`crate::heapfeed::Pending`), and a copy reads the
//! piece's length only.
//!
//! The heap written in place in the card's memory needs no upload memory, and this then finds
//! nothing to keep.
//!
//! Beside it, [`gap`]: the wider join of small writes, which in this feed is a number.

use std::sync::{Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::{D3D12_RANGE, ID3D12Resource};

use crate::staging::{Made, Want};

/// Largest dedicated upload buffer kept in the pool.
const ONE_MOST: u64 = 32 << 20;
/// Maximum total bytes and buffer count retained.
const MOST_BYTES: u64 = 64 << 20;
const MOST_COUNT: usize = 4;
/// Allocation rounding granularity.
const STEP: u64 = 1 << 20;
/// Idle sweeps before retiring an unused pooled buffer.
const IDLE_SWEEPS: u8 = 3;

/// `CMAC_FEED_KEEP_UPLOAD`: read once, said once.
fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::lmbsmall::on(&ON, "CMAC_FEED_KEEP_UPLOAD", "the fed heap's large upload buffers are kept and used again")
}

/// `GAP_MOST`: the bytes between two small writes that are copied with them.
const WIDER_GAP: u64 = 4096;

/// The gap between two small writes of the fed heap that makes them one copy, where
/// `CMAC_HEAP_GAP` names none: `usual`, or [`WIDER_GAP`] with `CMAC_FEED_MERGE=1`. Off unless
/// asked for, as there: its author says the wider join can copy stale memory, which is a wrong
/// picture.
///
/// Another port joins a thread's announcement to its last one over a gap; this feed joins the
/// small writes of all threads over a gap when they go up (`super::coalesce_spans_into`), so the
/// switch is the same join with the width. What could be wrong with a joined gap is what another
/// port says of its own: the bytes in it were never announced and may be newer than the writes
/// beside them. As with the usual gap, none is joined across the card's own memory, across a
/// larger copy of the same submission, or before the card's own ranges are known.
pub(super) fn gap(usual: u64) -> u64 {
    static ON: OnceLock<bool> = OnceLock::new();
    if crate::lmbsmall::asked(&ON, "CMAC_FEED_MERGE", "the fed heap's small writes up to 4 KiB apart are one copy") {
        WIDER_GAP.max(usual)
    } else {
        usual
    }
}

/// A buffer kept: where it is mapped, its length, the submission whose copies read it last, and
/// how many sweeps found it idle since.
struct Entry<B> {
    buffer: B,
    data: *mut u8,
    len: u64,
    sent_in: u64,
    idle_sweeps: u8,
}

struct Pool<B> {
    kept: Vec<Entry<B>>,
}

// SAFETY: `data` points into a persistently mapped upload buffer owned by `Entry::buffer`;
// all access is serialized by `POOL`; D3D12 resources are free-threaded.
unsafe impl<B> Send for Pool<B> {}

impl<B> Pool<B> {
    const fn new() -> Pool<B> {
        Pool { kept: Vec::new() }
    }

    fn bytes(&self) -> u64 {
        self.kept.iter().map(|e| e.len).sum()
    }

    /// The smallest buffer of `len` bytes or more whose last copy has finished.
    fn take(&mut self, len: u64, finished: u64) -> Option<Entry<B>> {
        let i = self
            .kept
            .iter()
            .enumerate()
            .filter(|(_, e)| e.len >= len && e.sent_in <= finished)
            .min_by_key(|(_, e)| e.len)
            .map(|(i, _)| i)?;
        Some(self.kept.swap_remove(i))
    }

    /// Keeps `e`. What went to make room for it; and `e` itself where there is none (every kept
    /// one is still read) or it is too large.
    #[cfg(test)]
    fn put(&mut self, e: Entry<B>, finished: u64) -> (Vec<Entry<B>>, Option<Entry<B>>) {
        self.put_within(e, finished, (MOST_COUNT, MOST_BYTES))
    }

    /// [`Pool::put`] with the most buffers and bytes kept given ([`limits`]).
    fn put_within(&mut self, e: Entry<B>, finished: u64, (count, bytes): (usize, u64)) -> (Vec<Entry<B>>, Option<Entry<B>>) {
        if e.len > ONE_MOST {
            return (Vec::new(), Some(e));
        }
        let mut gone = Vec::new();
        while self.kept.len() >= count || self.bytes() + e.len > bytes {
            let idle = self
                .kept
                .iter()
                .enumerate()
                .filter(|(_, k)| k.sent_in <= finished)
                .min_by_key(|(_, k)| k.len)
                .map(|(i, _)| i);
            match idle {
                Some(i) => gone.push(self.kept.swap_remove(i)),
                None => return (gone, Some(e)),
            }
        }
        self.kept.push(e);
        (gone, None)
    }

    /// The buffers found idle by [`IDLE_SWEEPS`] sweeps.
    fn sweep(&mut self, finished: u64) -> Vec<Entry<B>> {
        let mut gone = Vec::new();
        let mut i = 0;
        while i < self.kept.len() {
            let e = &mut self.kept[i];
            if e.sent_in <= finished {
                e.idle_sweeps += 1;
                if e.idle_sweeps >= IDLE_SWEEPS {
                    gone.push(self.kept.swap_remove(i));
                    continue;
                }
            }
            i += 1;
        }
        gone
    }
}

static POOL: Mutex<Pool<ID3D12Resource>> = Mutex::new(Pool::new());

/// [`Want::make`], with a kept buffer where one holds a piece that gets a buffer of its own; no
/// lock of the feed's held. A new one is made a little larger, so that the next frame's fits.
pub(super) fn make(want: Want) -> Option<Made> {
    if !on() {
        return want.make();
    }
    let Some(len) = want.own_len() else {
        return want.make();
    };
    let hit = POOL.lock().unwrap_or_else(|e| e.into_inner()).take(len, crate::host::finished());
    if let Some(e) = hit {
        return Some(Made::own_buffer(e.buffer, e.data, e.len));
    }
    want.with_len(grown(len)).make()
}

fn grown(len: u64) -> u64 {
    if len > ONE_MOST {
        return len;
    }
    (len + len / 8).next_multiple_of(STEP).min(ONE_MOST).max(len)
}

/// `buffer`, an upload buffer of its own whose copies submission `number` reads, is kept; or
/// given back for the caller to let go as before.
pub(crate) fn keep(buffer: ID3D12Resource, number: u64) -> Option<ID3D12Resource> {
    if !on() {
        return Some(buffer);
    }
    // SAFETY: live D3D12 buffer.
    let len = unsafe { buffer.GetDesc() }.Width;
    if len > ONE_MOST {
        return Some(buffer);
    }
    let nothing = D3D12_RANGE { Begin: 0, End: 0 };
    let mut data = std::ptr::null_mut();
    // SAFETY: upload buffer mapped persistently when created; nested Map/Unmap with empty read/written ranges
    // returns the same mapped pointer without altering mapping lifetime.
    let mapped = unsafe { buffer.Map(0, Some(&raw const nothing), Some(&mut data)) }.is_ok();
    if !mapped || data.is_null() {
        return Some(buffer);
    }
    // SAFETY: pairs with the nested Map above.
    unsafe { buffer.Unmap(0, Some(&raw const nothing)) };
    let entry = Entry { buffer, data: data.cast(), len, sent_in: number, idle_sweeps: 0 };
    let most = limits(holds_idle());
    let (gone, back) = POOL.lock().unwrap_or_else(|e| e.into_inner()).put_within(entry, crate::host::finished(), most);
    let_go(gone);
    back.map(|e| e.buffer)
}

/// Whether idle buffers stay until the PC's memory runs short (`CMAC_KEEP_EMPTY_HEAPS`, as the
/// heaps of placed buffers: `crate::heaps`).
///
/// 2026-12-28: in a player's session 64 MiB of them went after three idle seconds, one of them for
/// 188 ms, and the frame waited as long. The next burst makes them again.
fn holds_idle() -> bool {
    crate::heaps::keep_empties_on() && !crate::commit::pressed()
}

/// The most buffers and bytes kept: the double while idle ones stay, so that a burst's large
/// ones do not push out those of every frame.
fn limits(holds: bool) -> (usize, u64) {
    if holds { (2 * MOST_COUNT, 2 * MOST_BYTES) } else { (MOST_COUNT, MOST_BYTES) }
}

/// One idle sweep ([`super::trim_uploads`]).
pub(super) fn sweep() {
    if !on() || holds_idle() {
        return;
    }
    let gone = POOL.lock().unwrap_or_else(|e| e.into_inner()).sweep(crate::host::finished());
    let_go(gone);
}

/// Every kept buffer no submission reads any more is let go: memory was refused
/// (`crate::cardmem::commit`).
pub(crate) fn empty() {
    if !on() {
        return;
    }
    let finished = crate::host::finished();
    let mut gone = Vec::new();
    {
        let mut pool = POOL.lock().unwrap_or_else(|e| e.into_inner());
        for e in std::mem::take(&mut pool.kept) {
            if e.sent_in <= finished { gone.push(e) } else { pool.kept.push(e) }
        }
    }
    let_go(gone);
}

/// Buffers let go through the path every upload buffer goes.
fn let_go(gone: Vec<Entry<ID3D12Resource>>) {
    if gone.is_empty() {
        return;
    }
    let bytes = gone.iter().map(|e| e.len as usize).sum();
    crate::host::retire_release_many(gone.len(), bytes, gone.into_iter().map(|e| e.buffer).collect());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(id: u32, len: u64, sent_in: u64) -> Entry<u32> {
        Entry { buffer: id, data: std::ptr::null_mut(), len, sent_in, idle_sweeps: 0 }
    }

    const MB: u64 = 1 << 20;

    /// While idle buffers stay, a burst's two largest leave room for those of every frame.
    #[test]
    fn a_bursts_large_buffers_do_not_push_out_the_frames_own() {
        let kept = |most| {
            let mut pool = Pool::new();
            let mut gone = 0;
            for (id, len) in [(1, 32 * MB), (2, 32 * MB), (3, 13 * MB), (4, 13 * MB), (5, 13 * MB)] {
                let (went, back) = pool.put_within(e(id, len, 1), 9, most);
                gone += went.len() + usize::from(back.is_some());
            }
            (pool.kept.len(), gone)
        };
        assert_eq!(kept(limits(true)), (5, 0));
        assert!(kept(limits(false)).1 > 0, "with the usual bounds some went");
    }

    #[test]
    fn in_use_buffer_is_never_reused() {
        let mut pool = Pool::new();
        assert!(pool.put(e(1, 13 * MB, 10), 9).1.is_none());
        assert!(pool.take(12 * MB, 9).is_none());
        assert_eq!(pool.take(12 * MB, 10).map(|e| e.buffer), Some(1));
        assert!(pool.kept.is_empty());
    }

    #[test]
    fn smallest_fitting_finished_buffer_is_reused() {
        let mut pool = Pool::new();
        for (id, len) in [(1, 20 * MB), (2, 13 * MB), (3, 11 * MB)] {
            assert!(pool.put(e(id, len, 1), 0).1.is_none());
        }
        assert_eq!(pool.take(12 * MB, 5).map(|e| e.buffer), Some(2));
        assert_eq!(pool.take(12 * MB, 5).map(|e| e.buffer), Some(1));
        assert!(pool.take(12 * MB, 5).is_none());
    }

    #[test]
    fn idle_buffers_evict_after_three_sweeps() {
        let mut pool = Pool::new();
        assert!(pool.put(e(1, 12 * MB, 5), 4).1.is_none());
        assert!(pool.put(e(2, 12 * MB, 50), 4).1.is_none());
        assert!(pool.sweep(10).is_empty());
        assert!(pool.sweep(10).is_empty());
        let gone = pool.sweep(10);
        assert_eq!(gone.iter().map(|g| g.buffer).collect::<Vec<_>>(), vec![1]);
        assert_eq!(pool.kept.len(), 1);
    }

    #[test]
    fn grown_rounds_up_with_headroom_up_to_cap() {
        assert_eq!(grown(12 * MB), 14 * MB);
        assert_eq!(grown(31 * MB), 32 * MB);
        assert_eq!(grown(40 * MB), 40 * MB);
    }

    #[test]
    fn with_every_kept_buffer_still_read_the_next_one_is_given_back() {
        let mut pool = Pool::new();
        for id in 0..MOST_COUNT as u32 {
            assert!(pool.put(e(id, 12 * MB, 20), 10).1.is_none());
        }
        let (gone, back) = pool.put(e(9, 12 * MB, 21), 10);
        assert!(gone.is_empty(), "nothing the card reads is let go");
        assert_eq!(back.map(|e| e.buffer), Some(9));
        // Once they have finished, the smallest idle one makes room.
        let (gone, back) = pool.put(e(10, 14 * MB, 22), 20);
        assert_eq!((gone.len(), back.is_none()), (1, true));
        assert!(pool.kept.len() <= MOST_COUNT && pool.bytes() <= MOST_BYTES);
        // And one over the most a buffer may have is never kept.
        assert_eq!(pool.put(e(11, ONE_MOST + 1, 1), 20).1.map(|e| e.buffer), Some(11));
    }

    #[test]
    fn a_buffer_taken_again_is_kept_under_its_new_submission_only() {
        let mut pool = Pool::new();
        assert!(pool.put(e(1, 13 * MB, 5), 5).1.is_none());
        let mut again = pool.take(12 * MB, 5).expect("finished");
        assert!(pool.take(12 * MB, 5).is_none(), "it is with its writer, not in the pool");
        again.sent_in = 8;
        assert!(pool.put(again, 7).1.is_none());
        assert!(pool.take(12 * MB, 7).is_none(), "submission 8 still reads it");
        assert!(pool.take(12 * MB, 8).is_some());
    }

    #[test]
    fn the_gap_is_never_narrower_than_the_usual_one() {
        assert!(gap(2048) >= 2048 && gap(1 << 16) == 1 << 16);
    }
}
