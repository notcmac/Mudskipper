//! `CMAC_OBJECT_DIRECT` (on unless `0`): a buffer object's copy in card memory the CPU maps,
//! and the whole object written there in place at its first use and at each write lock's
//! close, where that is as safe as the queued upload it replaces. The bytes then need no
//! upload memory, no copy on the copy queue and no wait of a submission for it.
//!
//! From vodka (skuza-oss/vodka, GPL-3.0-or-later), v0.9.0 (e71f45a),
//! `crates/larp-gpu/src/shadow/objdirect.rs` (`LARP_OBJECT_DIRECT`, off there; LarpCity #5707
//! after Nipeno's `RicerBoy/DropItLikeItsHot#289` design, its first use after
//! ka1qux/clancy-larp b7352bf0), 2026-12-22.
//!
//! The rule is the fed heap's ([`crate::heapfeed::direct_may_write`]) with the object as its
//! one stripe. Two marks: the submission whose take of the queued uploads
//! ([`super::owned_sends`]) took an upload of the copy ([`PENDING`] while one waits), and the
//! first submission that can see the newest write in place. A close is queued as before while
//! a queued upload of the copy has not run, while a submission in flight is the first to see
//! the copy's newest write in place, and between a submission's cut ([`cut`]) and its hand-over
//! to the card ([`executed`]). It is decided under `OWNED_SENDS`, so in order with the uploads
//! queued around it and with the cut, which counts it among the writers it waits for. The
//! bytes are written with that lock let go, under the copy's own.
//!
//! Ours against vodka:
//! - vodka makes each such copy committed, a kernel allocation of its own, and takes every
//!   object out of the packed slabs for it. Here the small objects stay in the slabs
//!   (`crate::directslab`, `crate::copyheaps`), and a copy is a piece of a heap of mapped card
//!   memory (`crate::heaps` `Kind::CardMapped`): thousands of them are made at a world's first
//!   frame. A piece is not zeroed: the first write zeroes the copy's tail as well.
//! - The numbers of cut and executed submissions are kept here, whatever `CMAC_HEAP_DIRECT`
//!   says.
//! - Two writes of one copy take its lock after `OWNED_SENDS` is let go: whichever comes last
//!   has read title memory last, so the order of the two does not matter, and nobody waits for
//!   a write with every upload's lock held. Closes queued instead read with it let go too
//!   (`CMAC_UNLOCK_COPY_OFFLOCK`).
//! - Not with `CMAC_OBJECT_SPANS`, which cuts the uploads and needs all of them queued.
//!
//! The mapping is write-combined card memory: written front to back, never read.
//! Without GPU upload heaps (Windows 11 24H2 or later, a large BAR) nothing changes.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Acquire, Ordering::Relaxed, Ordering::Release, Ordering::SeqCst};
use std::sync::{Arc, Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_RANGE, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COMMON, ID3D12Resource,
};

use super::{OWNED_SENDS, Shadow, Upload, Writers, Writing};

/// A copy's mark while an upload of it waits for a take.
const PENDING: u64 = u64::MAX;

/// Whether copies are made and written this way. Read once, said once.
pub(super) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let asked = cmac_core::switch::on_unless_off("CMAC_OBJECT_DIRECT");
        let heaps = asked && crate::host::host().is_some_and(|host| host.gpu_upload_heaps());
        let on = heaps && !super::object_spans();
        tracing::info!(
            on,
            gpu_upload_heaps = heaps,
            "buffer objects written in place in card memory the CPU maps (CMAC_OBJECT_DIRECT)"
        );
        on
    })
}

/// What such a copy has.
pub(super) struct Direct {
    /// Where the CPU maps the copy's buffer.
    map: usize,
    /// The newest submission whose take took an upload of the copy, and the first one that
    /// can see its newest write in place.
    marks: [AtomicU64; 2],
    /// Held while bytes are written in place.
    writing: Mutex<()>,
}

impl Direct {
    fn new(map: *mut u8) -> Direct {
        Direct { map: map as usize, marks: [const { AtomicU64::new(0) }; 2], writing: Mutex::new(()) }
    }

    /// With `OWNED_SENDS` held: whether the copy may be written now, and if so marked as first
    /// seen by the submission after `cut`.
    fn reserve(&self, finished: u64, cut: u64, executed: u64) -> bool {
        let may = executed == cut
            && crate::heapfeed::direct_may_write(self.marks[0].load(Relaxed), self.marks[1].load(Relaxed), finished, cut);
        if may {
            self.marks[1].fetch_max(cut + 1, Relaxed);
        }
        may
    }
}

/// A buffer of `size` bytes (whole 64 KiB steps) for an object's copy, mapped; `None` where
/// this is off or no such memory is to be had (the copy is made as before). Not zeroed.
pub(super) fn buffer(host: &crate::host::Host, size: u64) -> Option<(ID3D12Resource, Direct)> {
    // (Without the zeros a queued first upload could not fill the tail.)
    if !on() || host.zeros().is_none() {
        return None;
    }
    let buffer = crate::heaps::buffer(
        &host.device,
        crate::heaps::Kind::CardMapped,
        crate::hostmem::Pool::Copies,
        size,
        D3D12_RESOURCE_STATE_COMMON,
        D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
    )?;
    let nothing_read = D3D12_RANGE::default();
    let mut map = std::ptr::null_mut();
    // SAFETY: a live buffer in a heap the CPU maps, mapped for as long as it lives.
    let mapped = unsafe { buffer.Map(0, Some(&raw const nothing_read), Some(&mut map)) };
    if mapped.is_err() || map.is_null() {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::warn!("CMAC_OBJECT_DIRECT: a copy could not be mapped; it is fed through the copy queue (said once)");
        });
        return None;
    }
    crate::host::note_buffer("unordered access, placed, mapped", &buffer, size);
    Some((buffer, Direct::new(map.cast())))
}

/// The newest submission past its cut, and the newest one handed to the card.
static CUT: AtomicU64 = AtomicU64::new(0);
static EXECUTED: AtomicU64 = AtomicU64::new(0);

/// The writers in place, by the parity of the epoch they were decided in. A cut ends an epoch.
static WRITERS: Writers = Writers::new();
static EPOCH: AtomicUsize = AtomicUsize::new(0);

/// Submission `number` is past its last take of the queued uploads, under the submission lock:
/// a write decided from here on is first seen by the next one, and the bytes of those decided
/// before are waited for. Whether [`executed`] is to be told.
pub(crate) fn cut(number: u64) -> bool {
    if !on() {
        return false;
    }
    let ended = {
        let _sends = OWNED_SENDS.lock().unwrap_or_else(|e| e.into_inner());
        CUT.fetch_max(number, SeqCst);
        EPOCH.fetch_add(1, SeqCst)
    };
    WRITERS.wait(ended);
    true
}

/// Submission `number`'s lists are with the card.
pub(crate) fn executed(number: u64) {
    EXECUTED.fetch_max(number, Release);
}

/// An upload of `shadow` was queued (with `OWNED_SENDS` held).
pub(super) fn queued(shadow: &Shadow) {
    if let Some(d) = &shadow.object_direct {
        d.marks[0].store(PENDING, Relaxed);
    }
}

/// Submission `number` took the queued uploads, `shadow`'s among them (with `OWNED_SENDS`
/// held; a take empties the list).
pub(super) fn taken(shadow: &Shadow, number: u64) {
    if let Some(d) = &shadow.object_direct {
        d.marks[0].store(number, Relaxed);
    }
}

/// Since the last line: writes in place (count, bytes) and closes queued instead (count,
/// bytes).
static COUNTS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// A write in place decided and not done: the next cut waits for it.
pub(super) struct Write {
    shadow: Arc<Shadow>,
    why: Upload,
    _epoch: Writing<'static>,
}

/// Decides how the bytes of `shadow` go up. `None`: by a queued upload, as before. At a first
/// use the copy is not in the table yet, so the cut of any submission that can use it waits
/// for the write.
pub(super) fn begin(shadow: &Arc<Shadow>, why: Upload) -> Option<Write> {
    begin_with(shadow, why, shadow.len)
}

/// [`begin`] where `bytes` of the copy are to be written.
pub(super) fn begin_with(shadow: &Arc<Shadow>, why: Upload, bytes: u64) -> Option<Write> {
    let direct = shadow.object_direct.as_deref()?;
    if !shadow.uploaded.as_ref().is_some_and(|object| object.in_class()) {
        return None;
    }
    let sends = OWNED_SENDS.lock().unwrap_or_else(|e| e.into_inner());
    let may = direct.reserve(crate::host::finished(), CUT.load(SeqCst), EXECUTED.load(Acquire));
    let epoch = may.then(|| WRITERS.enter(EPOCH.load(SeqCst)));
    drop(sends);
    let at = if may { 0 } else { 2 };
    COUNTS[at].fetch_add(1, Relaxed);
    COUNTS[at + 1].fetch_add(bytes, Relaxed);
    Some(Write { shadow: shadow.clone(), why, _epoch: epoch? })
}

impl Write {
    /// The object's bytes, as they are now, into its copy, before this returns. With no lock
    /// of the table or of the uploads held.
    pub(super) fn finish(self) {
        let shadow = &self.shadow;
        let Some(direct) = shadow.object_direct.as_deref() else { return };
        let _writing = direct.writing.lock().unwrap_or_else(|e| e.into_inner());
        // (A first use's holds no close back: one may have come and gone already.)
        shadow.holds.forget();
        let len = shadow.len as usize;
        // SAFETY: the copy's mapping, `len` bytes at least, alive with `shadow`; the lock keeps
        // every other writer of it away, and the card reads it only behind a cut that waits
        // for this write.
        let into = unsafe { std::slice::from_raw_parts_mut(direct.map as *mut u8, len) };
        super::fill(shadow, self.why, into, false);
        if shadow.unzeroed && !shadow.tail_zeroed.swap(true, Relaxed) {
            let tail = super::unfilled_tail(shadow.host_shape().0, shadow.len) as usize;
            // SAFETY: the bytes of the same mapping past the object's, to the buffer's end.
            unsafe { std::ptr::write_bytes((direct.map as *mut u8).add(len), 0, tail) };
        }
        drain();
        // (The epoch is left when `self` goes, behind the drain.)
    }

    /// [`Write::finish`] of `runs` alone, what the copy does not hold ([`super::closesame`]).
    pub(super) fn finish_runs(self, same: &crate::same::Same, runs: &crate::same::Runs) {
        let shadow = &self.shadow;
        let Some(direct) = shadow.object_direct.as_deref() else { return };
        let _writing = direct.writing.lock().unwrap_or_else(|e| e.into_inner());
        same.write(shadow.start as usize, direct.map, runs);
        drain();
    }
}

/// The processor's write-combining buffers out to the card: an `SFENCE` on x86-64.
fn drain() {
    #[cfg(target_arch = "x86_64")]
    // SAFETY: only orders the CPU's own stores.
    unsafe {
        std::arch::x86_64::_mm_sfence()
    };
    #[cfg(not(target_arch = "x86_64"))]
    std::sync::atomic::fence(SeqCst);
}

/// With the frame line, when in use.
pub(super) fn line(frames: f64) {
    let c = COUNTS.each_ref().map(|c| c.swap(0, Relaxed) as f64);
    if c[0] + c[2] == 0.0 {
        return;
    }
    tracing::info!(
        "buffer objects written in place (CMAC_OBJECT_DIRECT) per frame: {:.1} ({:.2} MB); queued instead, an upload pending or \
         a submission in flight saw it {:.1} ({:.2} MB); {:.1} % in place",
        c[0] / frames,
        c[1] / 1e6 / frames,
        c[2] / frames,
        c[3] / 1e6 / frames,
        100.0 * c[0] / (c[0] + c[2]),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    // vodka v0.9.0 `mapped_first_write_serializes_closes_and_marks_the_next_cut`.
    #[test]
    fn a_write_in_place_is_marked_for_the_next_cut() {
        let mut byte = 0u8;
        let direct = Direct::new(&raw mut byte);
        assert!(direct.reserve(8, 10, 10), "a new mapping has no copies on their way");
        assert_eq!(direct.marks[1].load(Relaxed), 11);
        // Before the cut of 11 the same bytes may be written again; once it is cut, the card
        // has to have finished it.
        assert!(direct.reserve(8, 10, 10));
        assert!(!direct.reserve(10, 11, 11));
        assert!(direct.reserve(11, 11, 11));
        assert_eq!(direct.marks[1].load(Relaxed), 12);
    }

    // vodka v0.9.0 `mapped_first_write_falls_back_across_a_cut_or_queued_copy`.
    #[test]
    fn a_write_is_queued_between_a_cut_and_its_execute_and_behind_a_queued_upload() {
        let mut byte = 0u8;
        let direct = Direct::new(&raw mut byte);
        assert!(!direct.reserve(4, 5, 4));
        direct.marks[0].store(PENDING, Relaxed);
        assert!(!direct.reserve(5, 5, 5));
        direct.marks[0].store(6, Relaxed);
        assert!(!direct.reserve(5, 6, 6));
        assert_eq!(direct.marks[1].load(Relaxed), 0);
        assert!(direct.reserve(6, 6, 6));
    }
}
