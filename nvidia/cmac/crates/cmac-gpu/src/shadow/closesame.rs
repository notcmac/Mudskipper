//! `CMAC_OBJECT_SAME` (on unless `0`; needs `CMAC_UNLOCK_COPY_OFFLOCK`, not with
//! `CMAC_OBJECT_SPANS`): the close of a write lock on a buffer object or on a
//! taken buffer sends only the bytes its copy on the card does not hold
//! ([`crate::same`]). Ours, 2026-12-25.
//!
//! The title's unlock names no written range, so every close sent the whole
//! object ([`super::owned_upload`]). [`super::unchanged`] leaves a close out whose
//! object did not change at all, by one hash of it all, and only where the copy is
//! not written in place; [`super::owned_upload_span`] keeps every object's bytes a
//! second time. Here a hash is kept for each KiB.
//!
//! **Order.** A copy's lock (`Shadow::closing`) is held from before the bytes are
//! compared until the changed ones are in place or in their pieces: closes of one
//! copy go one after the other, and what a close compares with is what the one
//! before it sent. Only a copy's first upload does not take that lock. Queued, it
//! is cut before another thread can find the copy; in place, it lets go what is
//! known before it reads ([`Holds::forget`]).
//!
//! **Whose copies.** A buffer object's while it is in its class (`crate::bufobj`):
//! the layer's uploads are then the only writers of the copy. A taken buffer's
//! too, but for the blocks that a shader or a copy on the card was ever given to
//! write ([`super::Shadow::card_may_write`]). Never a readback object's, nor a
//! copy whose memory is another resource's too (`crate::poolheap`).

use std::sync::atomic::{AtomicUsize, Ordering::SeqCst, fence};
use std::sync::{Arc, OnceLock};

use super::{OWNED_SENDS, OWNED_UPLOADS, OWNED_WAITING, OWNED_WRITERS, OwnedSend, Shadow, Upload, objdirect};
use crate::same::{Counts, Looked, Same, Views};

/// Unchanged bytes between two runs that are sent rather than have a copy of its
/// own for each.
const JOIN: usize = 4 << 10;

/// Read once, said once. (Not in a diagnostics build, whose check hashes whole
/// objects as they go up, nor while `CMAC_SAME_COUNT` counts them.)
fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = cfg!(not(feature = "diagnostics"))
            && cmac_core::switch::on_unless_off("CMAC_OBJECT_SAME")
            && super::copy_off_lock()
            && !super::object_spans()
            && !crate::sameness::on();
        tracing::info!(on, "of buffer objects and taken buffers only what the card does not hold goes over (CMAC_OBJECT_SAME)");
        on
    })
}

/// What a copy holds, as far as it is known: from its first close on.
pub(super) struct Holds {
    same: OnceLock<Box<Same>>,
    /// From the first to the last byte the card was given to write.
    written: [AtomicUsize; 2],
    /// What unordered views of the copy show.
    views: Views,
}

impl Holds {
    pub(super) const fn new() -> Holds {
        Holds { same: OnceLock::new(), written: [AtomicUsize::new(usize::MAX), AtomicUsize::new(0)], views: Views::new() }
    }

    /// The card may write `[from, to)` of the copy from now on. How many bytes of
    /// them that was not known of, about (for a log).
    pub(super) fn card_writes(&self, from: usize, to: usize) -> usize {
        if from >= to {
            return 0;
        }
        let before = (self.written[0].fetch_min(from, SeqCst), self.written[1].fetch_max(to, SeqCst));
        // Either this finds what [`Holds::of`] makes, or that finds these two.
        fence(SeqCst);
        match self.same.get() {
            Some(same) => same.card_writes(from, to) * crate::same::BLOCK,
            None if before.0 <= from && to <= before.1 => 0,
            None => to - from,
        }
    }

    /// [`Same::lend`], for a copy of `len` bytes.
    fn lend(&self, len: usize, from: usize, to: usize) {
        self.of(len, &TAKEN).lend(from, to);
    }

    /// Whether the card is known to write all of `[from, to)`, or nobody asks.
    pub(super) fn told(&self, from: usize, to: usize) -> bool {
        if from >= to || !on() {
            return true;
        }
        match self.same.get() {
            Some(same) => same.told(from, to),
            None => self.written[0].load(SeqCst) <= from && to <= self.written[1].load(SeqCst),
        }
    }

    /// An unordered view of `[from, to)` of the copy is made, of this `shape` on the console.
    /// How many bytes the card may write from now on that it was not known to, about.
    pub(super) fn view_to_write(&self, from: usize, to: usize, shape: crate::same::Shape) -> usize {
        self.views.note(from, to, shape).map_or(0, |(from, to)| self.card_writes(from, to))
    }

    /// What the copy is known to hold ([`Same::known`]); none before its first close.
    pub(super) fn known(&self) -> Option<Vec<u64>> {
        self.same.get().map(|same| same.known())
    }

    /// Nothing is known any more.
    pub(super) fn forget(&self) {
        if let Some(same) = self.same.get() {
            same.forget(0, usize::MAX);
        }
    }

    /// Made at the first ask, for a copy of `len` bytes.
    fn of(&self, len: usize, counts: &'static Counts) -> &Same {
        if let Some(same) = self.same.get() {
            return same;
        }
        let same = self.same.get_or_init(|| Box::new(Same::new(len, JOIN, read, counts)));
        fence(SeqCst);
        let [from, to] = self.written.each_ref().map(|at| at.load(SeqCst));
        same.card_writes(from, to);
        same
    }
}

/// A range of a taken buffer that a list copies into on the card, until the card is
/// done with that list or it is let go without having run ([`Same::lend`]).
pub(crate) struct Lent {
    copy: Arc<Shadow>,
    from: usize,
    to: usize,
}

impl Drop for Lent {
    fn drop(&mut self) {
        if let Some(same) = self.copy.holds.same.get() {
            same.returned(self.from, self.to);
        }
    }
}

/// `list` copies into `[from, to)` of `shadow`, a taken buffer's copy; it holds what
/// this returns until it is done. `None`: nothing is kept of it ([`on`]).
pub(super) fn lend(shadow: &Arc<Shadow>, (from, to): (usize, usize)) -> Option<Lent> {
    if !on() || from >= to {
        return None;
    }
    shadow.holds.lend(shadow.len as usize, from, to);
    Some(Lent { copy: shadow.clone(), from, to })
}

/// Title memory, zeros for a page that is not readable ([`super::fill`]).
fn read(from: usize, into: *mut u8, len: usize) {
    // SAFETY: `len` writable bytes of the caller's.
    let into = unsafe {
        std::ptr::write_bytes(into, 0, len);
        std::slice::from_raw_parts_mut(into, len)
    };
    if !crate::host::read_title(from as *const u8, into) {
        into.fill(0);
    }
}

/// Whether what `shadow` holds is what its uploads carried, but for what the card
/// was given to write.
fn may(shadow: &Shadow) -> bool {
    let whose = match &shadow.uploaded {
        Some(object) => object.in_class(),
        None => shadow.taken && !shadow.shared && shadow.readback.is_none(),
    };
    // (A tail not zeroed yet goes with an upload of the whole.)
    whose && shadow.len as usize >= crate::same::LEAST && (!shadow.unzeroed || shadow.tail_zeroed.load(SeqCst))
}

static OBJECTS: Counts = Counts::new();
static TAKEN: Counts = Counts::new();

/// The close of a write lock on what `shadow` is the copy of. False: not one for
/// this way, and nothing is done.
pub(super) fn close(shadow: &Arc<Shadow>) -> bool {
    if !on() || !may(shadow) {
        return false;
    }
    let (title, len) = (shadow.start as usize, shadow.len as usize);
    let object = shadow.uploaded.is_some();
    let mut made: Option<crate::staging::Made> = None;
    loop {
        let closing = shadow.closing.lock().unwrap_or_else(|e| e.into_inner());
        let same = shadow.holds.of(len, if object { &OBJECTS } else { &TAKEN });
        // (A program that may use any view there is was bound since the views of
        // this copy were made.)
        if !object {
            let (from, to) = shadow.holds.views.written();
            same.card_writes(from, to);
        }
        crate::host::same_check_watches(shadow);
        let runs = {
            let looked = Looked::at(same, title, (0, len));
            // (Asked after the bytes are read: an object that left its class
            // meanwhile goes up whole, as every close of one outside it does.)
            if !may(shadow) {
                return false;
            }
            same.changed(0, len, looked.hashes())
        };
        let bytes: usize = runs.iter().map(|&(from, to)| to - from).sum();
        if !object && crate::host::same_check_on() {
            checked::closed(title, len, bytes, same);
        }
        if runs.is_empty() {
            count(object, bytes);
            drop(closing);
            drop(made);
            return true;
        }
        if object && let Some(write) = objdirect::begin_with(shadow, Upload::Written, bytes as u64) {
            write.finish_runs(same, &runs);
            count(object, bytes);
            drop(closing);
            drop(made);
            return true;
        }
        let mut sends = OWNED_SENDS.lock().unwrap_or_else(|e| e.into_inner());
        match sends.staging.cut_from(bytes as u64, &mut made) {
            Ok(crate::staging::Piece { buffer, mut offset, data, arena }) => {
                // As `queue` and `close_off_lock` do for the whole of it.
                let ticket = same.queued(&runs);
                for (n, &(from, to)) in runs.iter().enumerate() {
                    let len = (to - from) as u64;
                    sends.sends.push(OwnedSend {
                        copy: shadow.clone(),
                        upload: buffer.clone(),
                        offset,
                        at: shadow.base_offset() + from as u64,
                        len,
                        tail: 0,
                        arena,
                        beside: n != 0,
                    });
                    offset += len;
                }
                objdirect::queued(shadow);
                shadow.sent.cut();
                OWNED_WAITING.store(true, std::sync::atomic::Ordering::Release);
                let writing = OWNED_WRITERS.enter(sends.generation);
                drop(sends);
                same.take(title, ticket, &runs, data);
                drop(writing);
                count(object, bytes);
                drop(closing);
                drop(made);
                return true;
            }
            Err(want) => {
                drop(sends);
                drop(closing);
                drop(made.take());
                // (Compared again with it: another close may have gone ahead.)
                match want.make_for_close() {
                    Some(m) => made = Some(m),
                    None => {
                        super::no_upload(shadow);
                        return true;
                    }
                }
            }
        }
    }
}

/// `CMAC_SAME_CHECK`: which taken buffers' closes go over.
mod checked {
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    /// By title address: the length, the closes, the bytes sent, and the KiBs of
    /// them that were unchanged, but the card's to write.
    static CLOSED: Mutex<BTreeMap<usize, [usize; 4]>> = Mutex::new(BTreeMap::new());

    #[cold]
    pub(super) fn closed(title: usize, len: usize, bytes: usize, same: &crate::same::Same) {
        let anyway: u64 = same.sent_anyway().iter().map(|&(.., blocks)| blocks).sum();
        let mut closed = CLOSED.lock().unwrap_or_else(|e| e.into_inner());
        let of = closed.entry(title).or_default();
        *of = [len, of[1] + 1, of[2] + bytes, of[3] + anyway as usize];
    }

    /// Those that sent the most since the last line.
    pub(super) fn line(frames: f64) {
        let closed = std::mem::take(&mut *CLOSED.lock().unwrap_or_else(|e| e.into_inner()));
        let mut closed: Vec<(usize, [usize; 4])> = closed.into_iter().collect();
        closed.sort_unstable_by_key(|&(_, [.., sent, _])| std::cmp::Reverse(sent));
        let words = closed.iter().take(16).map(|(title, [len, closes, sent, anyway])| {
            format!(
                "{len:#x} at {title:#x}: {:.2} closes, {:.0} KB sent, {:.0} of them unchanged",
                *closes as f64 / frames,
                *sent as f64 / 1e3 / frames,
                *anyway as f64 * 1.024 / frames,
            )
        });
        if !closed.is_empty() {
            tracing::info!("CMAC_SAME_CHECK: taken buffers closed, per frame: {}", words.collect::<Vec<_>>().join("; "));
        }
    }
}

/// With the counts of whole uploads.
fn count(object: bool, bytes: usize) {
    use std::sync::atomic::Ordering::Relaxed;
    if object {
        crate::bufobj::closed_in_part(bytes as u64);
    } else {
        let i = Upload::Written as usize * 2;
        OWNED_UPLOADS[i].fetch_add(1, Relaxed);
        OWNED_UPLOADS[i + 1].fetch_add(bytes as u64, Relaxed);
    }
}

/// With the frame line, when in use.
pub(super) fn line(frames: f64) {
    checked::line(frames);
    for (whose, counts) in [("buffer objects", &OBJECTS), ("taken buffers", &TAKEN)] {
        if let Some(words) = counts.words(frames) {
            tracing::info!("{whose}, only what the card does not hold sent (CMAC_OBJECT_SAME), closes per frame: {words}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the card was given to write before anything was kept is known from
    /// the first close on, and what it is given later at once.
    #[test]
    fn what_the_card_was_given_before_the_first_close_is_never_left_out() {
        static COUNTS: Counts = Counts::new();
        const KIB: usize = 1 << 10;
        let len = 64 * KIB;
        let title = vec![5u8; len];
        let mut card = vec![0u8; len];
        let holds = Holds::new();
        holds.card_writes(8 * KIB, 9 * KIB);
        holds.card_writes(20 * KIB, 20 * KIB);
        // (A view alone is no write.)
        // (What `note` answers depends on what the process bound: `crate::same`'s own test.)
        holds.views.note(30 * KIB, 31 * KIB, crate::same::Shape::Format);
        let same = holds.of(len, &COUNTS);
        let at = title.as_ptr() as usize;
        same.write(at, card.as_mut_ptr() as usize, &[(0, len)]);
        let runs = |same: &Same| same.changed(0, len, Looked::at(same, at, (0, len)).hashes());
        assert_eq!(runs(same)[..], [(8 * KIB, 9 * KIB)]);
        holds.card_writes(40 * KIB, 42 * KIB);
        assert_eq!(runs(same)[..], [(8 * KIB, 9 * KIB), (40 * KIB, 42 * KIB)]);
        holds.forget();
        assert_eq!(runs(holds.of(len, &COUNTS))[..], [(0, len)]);
    }
}
