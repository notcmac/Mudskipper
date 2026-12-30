//! The title's graphics heap as one buffer in the card's memory, fed from
//! title memory at the moments the title states a range of it written.
//!
//! Title memory stays what the title reads and writes. The heap's title
//! buffer (the title's resource over its transient pool, frame heaps and
//! pools) gets one buffer in the card's memory, which shaders bind and
//! which is the layer's only copy of it (`crate::shadow`, the fed heap).
//! Its whole range goes up once when it is made ([`fill`]). After that the
//! title-side hooks call [`written`] with each range the title announces:
//! the bytes are taken from title memory into upload memory at once, on the
//! caller's thread, and a copy of them into the card buffer is queued.
//! Ahead of every host submission the copies queued so far go to the copy
//! queue (`crate::host`, `Host::copy_send`), and the submission's queue
//! waits for them (`Host::behind_copies`). Nothing comes back from the card
//! and nothing is compared: the card's own writes live in the card buffer
//! alone, and the ranges the card alone writes (the title's frame heaps 4
//! and 5, [`cards_own`]) are never a copy's destination.
//!
//! The feed knows nothing of the title's structures: the hooks turn the
//! title's calls into byte ranges.
//!
//! The feed's lock protects what the feed holds; upload memory is made with
//! no lock held, since every submission takes the lock, and the range it
//! was made for is worked out again under the lock before it is cut
//! (`Feed`).
//!
//! Diagnostics builds, `CMAC_HEAP_CHECK=1`: the feed keeps a model in
//! the PC's memory of every byte it queued, the first fill's included, and
//! at each flip ([`flipped`]) compares title memory with it over the heap's
//! range but the transient pool ([`transient_pool`]), whose pages of
//! contexts still recording differ rightly. A difference is a CPU write no
//! announcement carried; one in the card's own ranges is a CPU write where
//! the design has the CPU write nothing. And at each list's submission
//! ([`Reads`]) it compares title memory with the model over the ranges of
//! the heap the list's binds read, the transient pool's included: a
//! difference there is bytes a list is sent to read that had not gone up
//! as they are, announced after the list or written after their
//! announcement.
//!
//! Such a difference is one of three things, which the submission alone
//! cannot tell apart: bytes the title wrote for the list's frame and
//! announced only after the submission (the card is stale for the list);
//! bytes inside a wide view that no shader of the list reads; bytes the
//! title already wrote for a later frame, or a list submitted late (a part
//! a queue held behind a wait). So each differing range is said with the
//! list's host queue, whether it is a released part, how many frame-heap
//! flips lie between the recording of its binds and its submission, the
//! program whose bind asked and the runs of differing bytes in it (where in
//! a view they lie); and it is followed ([`Follow`]) to the announcements
//! that cover its runs afterwards: which announcement, before the list's
//! flight landed or by which flip, and whether it carried the bytes the
//! list was sent beside, or never within [`FOLLOW_FLIPS`] flips.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::ID3D12Resource;

use crate::cardmem::again::Gate;
use crate::host::{CopyClass, CopyRef};
use crate::shadow::Shadow;
use crate::staging::{Made, Piece, Staging, Want};

mod fastcopy;
pub(crate) mod keep;
pub(crate) use keep::keep as keep_upload;

/// `CMAC_REBAR_FED_HEAP` (on), `CMAC_HEAP_DIRECT`: announcements written in place into
/// card memory the CPU maps.
mod direct;
mod kept;
/// Who had a large part of the heap marked as the card's to write.
mod lost;
/// `CMAC_AMD_HEAP_SAME` (AMD only): unchanged blocks left out on the copy-queue way.
mod amdsame;
pub(crate) use amdsame::{card_look as amd_same_card_look, reads_back as amd_same_reads_back, waited as amd_same_waited};

pub(crate) use direct::ListNames;

/// Whether the fed heap's card buffer is asked for in card memory the CPU maps
/// ([`direct`]).
pub(crate) fn direct_wanted() -> bool {
    direct::wanted()
}

/// Under the submission lock, just ahead of host submission `number`'s last take
/// of the queued copies: it is cut, a write in place decided from here on is
/// first seen by the next one, and the bytes of those decided before are waited
/// for ([`direct`]). `lists`: what its lists read of the heap. The submission
/// tells the guard once its lists are with the card ([`Cut::executed`]);
/// dropped untold, it tells itself, so that no path leaves the writes queued
/// for good. Nothing where the heap is not written in place.
pub(crate) fn cut<'a>(number: u64, lists: impl Iterator<Item = &'a ListNames>) -> Cut {
    // (`CMAC_OBJECT_DIRECT`: the buffer objects written in place, by numbers of their own.)
    let objects = crate::shadow::objdirect::cut(number);
    if !direct::wanted() {
        return Cut(objects.then_some(number));
    }
    direct::cut(number, lists);
    Cut(Some(number))
}

/// A bind of the list that notes `list` reads `len` bytes at title address
/// `address` of the fed heap: while the list is on the card, no write in
/// place changes them. `picked`: some of them, picked from the view heap.
pub(crate) fn reads(list: &ListNames, address: u64, len: u64, picked: bool) {
    let Some(at) = address.checked_sub(RANGE[0].load(Ordering::Acquire)).filter(|_| direct::in_use()) else { return };
    direct::reads(list, (at as usize, at.saturating_add(len) as usize), picked);
}

/// [`reads`] of several ranges (address, bytes) of one table, none of them picked from the view
/// heap, under one hold of the list's notes.
pub(crate) fn reads_all(list: &ListNames, ranges: impl Iterator<Item = (u64, u64)>) {
    if !direct::in_use() {
        return;
    }
    let start = RANGE[0].load(Ordering::Acquire);
    direct::reads_all(
        list,
        ranges.filter_map(|(address, len)| {
            let at = address.checked_sub(start)?;
            Some((at as usize, at.saturating_add(len) as usize))
        }),
    );
}

/// A shader or a copy on the card is given `len` bytes at title address
/// `address` of the fed heap to write (`by`: where in the layer): what the title
/// announces there goes over from now on whether it changed or not
/// (`CMAC_HEAP_SAME`, [`direct`]). Before the list that writes is with the card.
pub(crate) fn card_writes(address: u64, len: u64, by: &'static std::panic::Location<'static>) {
    given(address, len, by, None);
}

/// [`card_writes`], the way it came known already or not ([`lost`]).
fn given(address: u64, len: u64, by: &'static std::panic::Location<'static>, way: Option<lost::Way>) {
    let Some(at) = address.checked_sub(RANGE[0].load(Ordering::Acquire)).filter(|_| direct::in_use()) else { return };
    let (from, to) = (at as usize, at.saturating_add(len) as usize);
    // (A program whose bind names the whole heap and that writes nothing where the
    // title's processor alone does: `crate::same::KEEP_OFF_THE_PROCESSORS`.)
    let all = RANGE[1].load(Ordering::Acquire).saturating_sub(RANGE[0].load(Ordering::Acquire));
    // (`CMAC_HEAP_SAME_LOSE`: one of those is taken for another program, once.)
    let keeps = len > all / 2 && crate::same::keeps_off_the_processors(by) && !lost::takes_a_keeper();
    let new = if keeps { kept::card_writes(all as usize) } else { direct::card_writes(from, to) };
    if new >= lost::LEAST {
        lost::given(if keeps { Some(lost::Way::Keeper) } else { way }, (from, to - from), new, all as usize, by);
    }
    crate::same::say_given("the title's graphics heap", (from, to - from), new, by);
}

/// Whether [`card_writes`] was told of all of `len` bytes at title address
/// `address` of the fed heap, or need not be.
pub(crate) fn writes_told(address: u64, len: u64) -> bool {
    let Some(at) = address.checked_sub(RANGE[0].load(Ordering::Acquire)).filter(|_| direct::in_use()) else { return true };
    direct::writes_told(at as usize, at.saturating_add(len) as usize)
}

/// What the unordered views of the fed heap show ([`crate::same::ViewBlocks`]).
static VIEWS: crate::same::ViewBlocks = crate::same::ViewBlocks::new();

/// An unordered view of `len` bytes at title address `address` of the fed heap
/// is made: nobody writes through it until a program is bound that names it, or
/// one that may use any of this `shape` ([`crate::same::picks`]).
pub(crate) fn view_to_write(address: u64, len: u64, shape: crate::same::Shape, by: &'static std::panic::Location<'static>) {
    let (heap, end) = (RANGE[0].load(Ordering::Acquire), RANGE[1].load(Ordering::Acquire));
    if address < heap || address >= end {
        return;
    }
    let (from, to) = ((address - heap) as usize, (address.saturating_add(len).min(end) - heap) as usize);
    if let Some((from, to)) = VIEWS.note(from, to, shape) {
        given(heap + from as u64, (to - from) as u64, by, Some(lost::Way::View));
    }
}

/// Program `hash`, about to be bound, stores and may use a view that its bind
/// does not name.
#[track_caller]
pub(crate) fn picks_views(hash: &str, how: &crate::tune::check::sites::Picks) {
    if crate::same::picks(hash, how) {
        for (from, to) in VIEWS.written() {
            let at = RANGE[0].load(Ordering::Acquire) + from as u64;
            given(at, (to - from) as u64, std::panic::Location::caller(), Some(lost::Way::Picked));
        }
    }
}

/// Program `hash`, that may write, is bound on this thread: counted if it had a large part
/// of the heap marked ([`lost`]).
#[inline]
pub(crate) fn writer_bound(hash: &str) {
    lost::bound(hash);
}

/// For `CMAC_SAME_CHECK`: what the card buffer is known to hold, a hash per block
/// ([`crate::same::Same::known`]); `None` with `CMAC_HEAP_SAME` off.
pub(crate) fn known() -> Option<Vec<u64>> {
    direct::known()
}

/// For `CMAC_SAME_CHECK`: the ranges the card alone writes ([`cards_own`]), and
/// the processor's parts ([`processors_part`]: from, to and the part's end), as heap
/// offsets in KiB.
pub(crate) fn parts_kib() -> (Vec<(usize, usize)>, Vec<(usize, usize, usize)>) {
    let (start, _) = range();
    let kib = |&(a, b): &(usize, usize)| (a.saturating_sub(start) >> 10, b.saturating_sub(start) >> 10);
    let parts = kept::parts().into_iter().map(|(from, to, end)| (from >> 10, to >> 10, end >> 10));
    (cards_own_mine(|own| own.unwrap_or_default().iter().map(kib).collect()), parts.collect())
}

/// For `CMAC_SAME_CHECK`: [`crate::same::Same::sent_anyway`] of the heap.
pub(crate) fn sent_anyway() -> Vec<(usize, usize, u64)> {
    direct::sent_anyway()
}

/// Of the part `[from, end)` of title memory the title's processor alone writes
/// `[from, to)`: its two pools, and what of a frame heap's buffer lies below the
/// top cursor ([`kept`], 2026-12-25). Told at each frame flip, before it, by one
/// thread.
pub fn processors_part(from: usize, to: usize, end: usize) {
    let (heap, heap_end) = range();
    if heap != 0 && heap <= from && from <= to && end <= heap_end {
        kept::told(from - heap, to - heap, end - heap);
    }
}
/// [`reads`] for a list whose shaders pick buffers from the view heap, where
/// the frame's pass over that heap was made for another list.
pub(crate) fn picked(list: &ListNames) {
    direct::picked(list);
}

/// A submission cut and not yet with the card ([`cut`]).
pub(crate) struct Cut(Option<u64>);

impl Cut {
    pub(crate) fn executed(&mut self) {
        if let Some(number) = self.0.take() {
            direct::executed(number);
            crate::shadow::objdirect::executed(number);
        }
    }
}

impl Drop for Cut {
    fn drop(&mut self) {
        self.executed();
    }
}

/// The rule of a write in place ([`direct`]), for the buffer objects'
/// (`crate::shadow` `objdirect`).
pub(crate) fn direct_may_write(copy: u64, direct: u64, finished: u64, cut: u64) -> bool {
    direct::may_write(copy, direct, finished, cut)
}

/// What the title's announcement was (for the counts only).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// A cache write-back of cached heap memory.
    WriteBack,
    /// The frame heaps' flip: what was allocated after the write-back job.
    Flip,
    /// A transient page released.
    TransientRelease,
    /// A kept transient page at a kick, up to its cursor.
    TransientKick,
    /// A transient page its context retired and still holds, at the enqueue
    /// of lists that read it.
    TransientRetired,
    /// The material constants pool.
    Material,
    /// The record pool.
    RecordPool,
    /// The instance lists a view's finish job fills (frame heap 5).
    InstanceLists,
    /// A write of the layer's own into title memory ([`layer_wrote`]).
    Layer,
}

#[cfg(feature = "diagnostics")]
impl Event {
    /// The announcement in words, for the check's lines.
    fn words(self) -> &'static str {
        match self {
            Event::WriteBack => "a cache write-back",
            Event::Flip => "the frame heaps' flip",
            Event::TransientRelease => "a transient release",
            Event::TransientKick => "a transient kick",
            Event::TransientRetired => "a retired transient page at an enqueue",
            Event::Material => "the material constants",
            Event::RecordPool => "the record pool",
            Event::InstanceLists => "a view's instance lists",
            Event::Layer => "a write of ours",
        }
    }
}

/// How many [`Event`]s there are.
const EVENTS: usize = 9;

/// Whether the title-side hooks are all in ([`hooked`]).
static HOOKED: AtomicBool = AtomicBool::new(false);

/// Whether the heap is not fed: said once, at the first ask for its title
/// buffer that finds it cannot be ([`feeding`], [`refused`]).
static NOT_FED: AtomicBool = AtomicBool::new(false);

/// The title-side hooks are all in: announcements will come. Without this
/// the heap is not fed.
pub fn hooked() {
    HOOKED.store(true, Ordering::Relaxed);
}

/// Whether the heap is fed here (or is to be, once its title buffer is
/// asked for): otherwise a hook has nothing to tell.
pub fn on() -> bool {
    HOOKED.load(Ordering::Relaxed) && !NOT_FED.load(Ordering::Acquire)
}

/// A title buffer `[start, start + len)` of the graphics heap is asked for
/// a copy (`crate::shadow`): whether the heap is fed. Says once why not.
pub(crate) fn feeding(start: u64, len: u64) -> bool {
    if NOT_FED.load(Ordering::Acquire) {
        return false;
    }
    if made() {
        return true;
    }
    if !HOOKED.load(Ordering::Relaxed) {
        refused(
            start,
            len,
            "the heap events' hooks, the title's statements that a range of the heap is written, are not all in \
             for this build (`apps/cmac` `heap_events`)",
        );
        return false;
    }
    if !crate::titleviews::shown(start as usize, len as usize) {
        refused(start, len, "the runtime's views do not show all of its memory");
        return false;
    }
    true
}

/// The heap is not fed from now on, for `why`: each title buffer in it has
/// a host copy of its own, as other title memory (said once).
pub(crate) fn refused(start: u64, len: u64, why: &str) {
    if !NOT_FED.swap(true, Ordering::AcqRel) {
        tracing::warn!("the title's graphics heap {start:#x}+{len:#x} is not fed, its buffers have host copies of their own: {why}");
    }
}

/// Whether the card buffer is made ([`fill`]).
pub(crate) fn made() -> bool {
    RANGE[1].load(Ordering::Acquire) != 0
}

/// A title buffer `[start, start + len)` of the graphics heap that the fed
/// heap does not hold has a host copy of its own beside it (said once: the
/// heap has one title buffer over all of it, and that is what is fed).
pub(crate) fn beside(start: u64, len: u64) {
    static SAID: std::sync::Once = std::sync::Once::new();
    SAID.call_once(|| {
        tracing::warn!(
            "the title's graphics heap: a title buffer {start:#x}+{len:#x} outside the fed heap's range has a host copy of its own (said once)"
        )
    });
}

/// A named part of the heap's title memory, `[from, to)`, for the check's
/// report ([`regions`]).
#[derive(Clone, Copy, Debug)]
pub struct Region {
    pub name: &'static str,
    pub from: usize,
    pub to: usize,
}

/// A copy queued: `len` bytes from `offset` of upload buffer `buffer` (cut
/// from arena `arena`, `crate::staging::Piece`), to offset `at` of the card
/// buffer.
pub(crate) struct Queued {
    /// Its place among all copies queued, whichever shard queued it
    /// ([`SEQ`]): copies go to the card in this order.
    pub(crate) seq: u64,
    pub(crate) buffer: ID3D12Resource,
    pub(crate) offset: u64,
    pub(crate) arena: Option<usize>,
    pub(crate) at: u64,
    pub(crate) len: u64,
    /// Number of [`Staging`] arena cuts coalesced into this copy, so
    /// [`Staging::taken`] decrements `waiting` once per cut. (0 for all but the
    /// first of the copies out of one cut, [`Shard::stage_runs`].)
    pieces: u32,
}

impl Queued {
    /// Whether its upload buffer is one of its own and this copy the one that
    /// lets it go once it has run.
    pub(crate) fn owns_buffer(&self) -> bool {
        self.arena.is_none() && self.pieces > 0
    }
}

#[cfg(test)]
pub(crate) fn test_upload(buffer: ID3D12Resource, len: u64) -> Queued {
    Queued { seq: next_seq(), buffer, offset: 0, arena: None, at: 0, len, pieces: 1 }
}

/// The card buffer and what it is of.
struct Heap {
    /// Title memory `[start, end)`: the heap's title buffer.
    start: usize,
    end: usize,
    /// Its copy, the fed heap (`Shadow::fed`), which holds the card buffer.
    shadow: Arc<Shadow>,
}

/// Maximum announcement size buffered into cached RAM for coalescing before
/// upload staging (`heapfeed` small-write coalescer).
const SMALL_MAX: usize = 4096;
/// Default maximum byte gap between two small fed-heap writes that may be bridged (from
/// CPU title memory, only when outside `cards_own`) into a single sequential staging
/// write and `CopyBufferRegion`.
const COALESCE_GAP: u64 = 2048;
/// Maximum cached-RAM scratch buffered before forcing a flush to upload staging.
const SCRATCH_CAP: usize = 4 << 20;
/// Maximum buffered small writes. `SCRATCH_CAP` bounds the snapshotted payload
/// bytes, but each announcement also keeps a `SmallWrite` and each flush plan a
/// `CoalescedBlock` per sparse write, so the count is capped separately: the
/// metadata peak stays below `MAX_PENDING_WRITES * (16 + 40)` B (~448 KiB on
/// x64) however small the payload writes are.
const MAX_PENDING_WRITES: usize = 8192;
const SHARD_SCRATCH_CAP: usize = 1 << 20;
/// Maximum length of a single coalesced upload span (caps both `block_buf` and
/// per-block upload staging allocation even under sparse 1-byte writes).
const MAX_SPAN_BYTES: u64 = 256 << 10;
/// Maximum total gap bytes bridged across one flush batch.
const MAX_BRIDGED_GAP_BYTES: u64 = 1024 << 10;

/// The same gap decides whether a large write lies next to buffered ones (2026-12-10).
fn coalesce_gap() -> u64 {
    static GAP: OnceLock<u64> = OnceLock::new();
    *GAP.get_or_init(|| {
        std::env::var("CMAC_HEAP_GAP")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .unwrap_or_else(|| if crate::host::scatter::on() { default_gap(true) } else { keep::gap(default_gap(false)) })
            .min(MAX_SPAN_BYTES)
    })
}

/// With `CMAC_HEAP_SCATTER` a small copy costs an entry and no command: no byte that was
/// not written is read and sent to save one.
fn default_gap(scatter: bool) -> u64 {
    if scatter { 0 } else { COALESCE_GAP }
}

/// The largest write kept in a shard's scratch. With `CMAC_HEAP_SCATTER` the larger ones
/// go to upload memory at once, from where the shader reads them.
fn scratch_limit(scatter: bool) -> usize {
    if scatter { 255 } else { SMALL_MAX }
}

#[test]
fn the_scatter_bridges_no_gap_and_keeps_less_in_scratch() {
    assert_eq!((default_gap(false), scratch_limit(false)), (2048, SMALL_MAX));
    assert_eq!((default_gap(true), scratch_limit(true)), (0, 255));
}

fn coalesce_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        !std::env::var("CMAC_HEAP_COALESCE")
            .ok()
            .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no"))
    })
}

/// Whether a small write of `next` bytes must flush first: the buffered
/// metadata (write count) or the snapshot scratch (payload bytes) would exceed
/// its cap. Both are bounded independently of how small the writes are.
fn pending_over_cap(pending: usize, scratch: usize, next: usize) -> bool {
    pending >= MAX_PENDING_WRITES || scratch + next > SCRATCH_CAP
}

trait SmallEntry: Copy {
    fn at(&self) -> u64;
    fn len(&self) -> u32;
    /// Its place in time among the writes it is grouped with: a later
    /// write of the same bytes wins.
    fn order_key(&self) -> u64;
}


/// A snapshotted small fed-heap write buffered in `Feed::scratch`.
/// Every entry has `len > 0`, so `scratch_off` is strictly monotonically
/// increasing in chronological capture order across partial flush retries.
/// At most `MAX_PENDING_WRITES` entries are buffered ([`pending_over_cap`]),
/// bounding the coalescer's metadata independently of the payload bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SmallWrite {
    at: u64,
    scratch_off: u32,
    len: u32,
}

impl SmallEntry for SmallWrite {
    #[inline]
    fn at(&self) -> u64 {
        self.at
    }
    #[inline]
    fn len(&self) -> u32 {
        self.len
    }
    #[inline]
    fn order_key(&self) -> u64 {
        u64::from(self.scratch_off)
    }
}

/// A snapshotted small fed-heap write buffered in a shard's cached-RAM scratch
/// buffer, tagged with its global [`SEQ`] number and owning shard index so
/// cross-shard coalescing preserves exact chronological last-writer-wins order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ShardedSmallWrite {
    at: u64,
    seq: u64,
    scratch_off: u32,
    len: u16,
    shard: u8,
}

impl SmallEntry for ShardedSmallWrite {
    #[inline]
    fn at(&self) -> u64 {
        self.at
    }
    #[inline]
    fn len(&self) -> u32 {
        u32::from(self.len)
    }
    #[inline]
    fn order_key(&self) -> u64 {
        self.seq
    }
}

/// A coalesced `[start, end)` upload span referencing a contiguous slice
/// `writes[first..first + count]` inside the sorted `writes` buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CoalescedBlock {
    start: u64,
    end: u64,
    first: usize,
    count: usize,
    has_overlap: bool,
}

/// The sorted, disjoint ranges `skip` from the first that meets `[from, to)` on, or
/// `None` where none does: what an announcement holds is usually outside the card's own
/// ranges altogether, which the two outer bounds tell.
#[inline]
fn intersecting_tail(from: usize, to: usize, skip: &[(usize, usize)]) -> Option<&[(usize, usize)]> {
    if from >= to || to <= skip.first()?.0 || from >= skip.last()?.1 {
        return None;
    }
    let first = skip.partition_point(|&(_, end)| end <= from);
    (skip[first].0 < to).then_some(&skip[first..])
}

/// Returns whether `[from, to)` intersects any sorted, disjoint range in `skip`.
fn intersects_sorted(from: usize, to: usize, skip: &[(usize, usize)]) -> bool {
    intersecting_tail(from, to, skip).is_some()
}

/// Groups `writes` in-place into strictly disjoint coalesced `[start, end)`
/// blocks appended to `out`.
///
/// Strictly overlapping writes (`w.at < last.end`) always merge into the active
/// block so adjacent emitted blocks never overlap (preserving chronological
/// last-writer-wins across `copy_runs`). Touching writes merge while the span
/// stays within `max_span`. Gaps up to `max_gap` merge when `max_gap > 0`, the
/// title-memory gap `[heap_start + last.end, heap_start + w.at)` does not
/// intersect `cards_own`, the resulting span stays within `max_span`, and
/// cumulative bridged gap bytes stay within `max_total_gap` (reserving 25% of
/// `max_total_gap` for narrow `<= 64` B gaps so high-address pools are not
/// starved under large `max_gap`).
fn coalesce_spans_into<W: SmallEntry>(
    writes: &mut [W],
    heap_start: usize,
    cards_own: &[(usize, usize)],
    max_gap: u64,
    max_span: u64,
    max_total_gap: u64,
    out: &mut Vec<CoalescedBlock>,
) {
    writes.sort_unstable_by_key(|w| (w.at(), w.order_key()));
    coalesce_spans_sorted_into(writes, heap_start, cards_own, max_gap, max_span, max_total_gap, out);
}

/// [`coalesce_spans_into`] of writes sorted by where they go, then by time, already.
fn coalesce_spans_sorted_into<W: SmallEntry>(
    writes: &[W],
    heap_start: usize,
    cards_own: &[(usize, usize)],
    max_gap: u64,
    max_span: u64,
    max_total_gap: u64,
    out: &mut Vec<CoalescedBlock>,
) {
    out.clear();
    if writes.is_empty() {
        return;
    }
    debug_assert!(writes.is_sorted_by_key(|w| (w.at(), w.order_key())));
    let mut bridged_gap_total: u64 = 0;
    let large_gap_budget = (max_total_gap * 3) / 4;
    for (idx, &w) in writes.iter().enumerate() {
        let w_at = w.at();
        let w_end = w_at + u64::from(w.len());
        let merged = if let Some(last) = out.last_mut() {
            if w_at < last.end {
                if w_end > last.end {
                    last.end = w_end;
                }
                last.count += 1;
                last.has_overlap = true;
                true
            } else if w_at == last.end {
                if w_end - last.start <= max_span {
                    last.end = w_end;
                    last.count += 1;
                    true
                } else {
                    false
                }
            } else {
                let gap = w_at - last.end;
                let gap_cap = if gap <= 64 { max_total_gap } else { large_gap_budget };
                if max_gap > 0
                    && gap <= max_gap
                    && w_end - last.start <= max_span
                    && bridged_gap_total.saturating_add(gap) <= gap_cap
                {
                    let gap_from = heap_start.saturating_add(last.end as usize);
                    let gap_to = heap_start.saturating_add(w_at as usize);
                    if !intersects_sorted(gap_from, gap_to, cards_own) {
                        bridged_gap_total += gap;
                        last.end = w_end;
                        last.count += 1;
                        true
                    } else {
                        false
                    }
                } else {
                    false
                }
            }
        } else {
            false
        };
        if !merged {
            out.push(CoalescedBlock { start: w_at, end: w_end, first: idx, count: 1, has_overlap: false });
        }
    }
    // Split any oversized overlap chain into strictly disjoint `<= max_span`
    // windows so `block_buf` and upload staging stay bounded while preserving
    // chronological last-writer-wins semantics across the shared `group`.
    let cap = max_span.max(1);
    if out.iter().any(|b| b.end - b.start > cap) {
        let mut split = Vec::with_capacity(out.len());
        for b in out.drain(..) {
            if b.end - b.start <= cap {
                split.push(b);
            } else {
                let mut cur = b.start;
                while cur < b.end {
                    let next = cur.saturating_add(cap).min(b.end);
                    split.push(CoalescedBlock {
                        start: cur,
                        end: next,
                        first: b.first,
                        count: b.count,
                        has_overlap: b.has_overlap,
                    });
                    cur = next;
                }
            }
        }
        *out = split;
    }
}

/// Assembles the exact bytes for coalesced block `[span_start, span_end)` into
/// `out`: scans `group` to fill uncovered gaps via `read_gap(heap_offset, dst)`
/// (only called for gaps verified outside `cards_own`, where title memory is
/// CPU-owned), then sorts `group` by chronological `order_key` and replays
/// all snapshotted writes clipped to `[span_start, span_end)` so later
/// overlapping writes win byte-for-byte.
fn assemble_block_with<'a, W: SmallEntry>(
    span_start: u64,
    span_end: u64,
    group: &mut [W],
    out: &mut Vec<u8>,
    bytes_of: impl Fn(&W) -> &'a [u8],
    mut read_gap: impl FnMut(u64, &mut [u8]),
) {
    let block_len = (span_end - span_start) as usize;
    out.resize(block_len, 0);
    if group.len() > 1 && !group.is_sorted_by_key(|w| w.at()) {
        group.sort_unstable_by_key(|w| w.at());
    }
    let mut cursor = span_start;
    for w in group.iter() {
        let w_at = w.at();
        let a = w_at.max(span_start);
        let b = (w_at + u64::from(w.len())).min(span_end);
        if a >= b {
            continue;
        }
        if a > cursor {
            let gap_len = (a - cursor) as usize;
            let dst_off = (cursor - span_start) as usize;
            read_gap(cursor, &mut out[dst_off..dst_off + gap_len]);
        }
        if b > cursor {
            cursor = b;
        }
    }
    if cursor < span_end {
        let gap_len = (span_end - cursor) as usize;
        let dst_off = (cursor - span_start) as usize;
        read_gap(cursor, &mut out[dst_off..dst_off + gap_len]);
    }
    if group.len() > 1 {
        group.sort_unstable_by_key(|w| w.order_key());
    }
    for w in group.iter() {
        let w_at = w.at();
        let a = w_at.max(span_start);
        let b = (w_at + u64::from(w.len())).min(span_end);
        if a >= b {
            continue;
        }
        let dst_off = (a - span_start) as usize;
        let trim = (a - w_at) as usize;
        let len = (b - a) as usize;
        let src = bytes_of(w);
        out[dst_off..dst_off + len].copy_from_slice(&src[trim..trim + len]);
    }
}

fn assemble_block(
    span_start: u64,
    span_end: u64,
    group: &mut [SmallWrite],
    scratch: &[u8],
    out: &mut Vec<u8>,
    read_gap: impl FnMut(u64, &mut [u8]),
) {
    assemble_block_with(
        span_start,
        span_end,
        group,
        out,
        |w| &scratch[w.scratch_off as usize..w.scratch_off as usize + w.len as usize],
        read_gap,
    );
}

/// Compacts `scratch` in-place to retain only the bytes referenced by `pending`,
/// preserving chronological `scratch_off` ordering.
fn compact_pending_writes(pending: &mut [SmallWrite], scratch: &mut Vec<u8>) {
    if pending.is_empty() {
        scratch.clear();
        return;
    }
    pending.sort_unstable_by_key(|w| w.scratch_off);
    let mut new_off = 0usize;
    for w in pending.iter_mut() {
        let old_off = w.scratch_off as usize;
        let len = w.len as usize;
        if old_off != new_off {
            scratch.copy_within(old_off..old_off + len, new_off);
        }
        w.scratch_off = new_off as u32;
        new_off += len;
    }
    scratch.truncate(new_off);
}

/// Returns whether a direct write `[rel_from, rel_to)` intersects any buffered
/// small write or lies within `pad` bytes of one (which could be bridged during
/// coalescing). `[min_at, max_end)` is the bounding envelope of `pending`.
fn pending_conflicts(
    pending: &[SmallWrite],
    min_at: u64,
    max_end: u64,
    rel_from: u64,
    rel_to: u64,
    pad: u64,
) -> bool {
    let lo = rel_from.saturating_sub(pad);
    let hi = rel_to.saturating_add(pad);
    if lo >= max_end || hi <= min_at {
        return false;
    }
    pending.iter().any(|w| w.at < hi && w.at + u64::from(w.len) > lo)
}

/// Keeps only the un-flushed tail of `writes` starting at `first_unflushed`.
fn retain_unflushed_writes(writes: &mut Vec<SmallWrite>, first_unflushed: usize) {
    writes.drain(..first_unflushed);
}

/// What the feed holds, under one lock: an announcement takes its bytes and
/// queues its copy under it, so the copies are queued in the order the
/// bytes were taken, whatever threads announce.
///
/// The lock protects what the feed holds; the host's calls that make memory
/// (upload memory, `crate::staging`) are made with no lock held, since every
/// submission takes this lock ([`send`]). Where a range needs upload memory
/// not yet made, the announcement lets the lock go, has it made, takes the
/// lock again and goes on from that range ([`written`], [`fill`]).
struct Feed {
    heap: Option<Heap>,
    queued: Vec<Queued>,
    pending_small: Vec<SmallWrite>,
    pending_min_at: u64,
    pending_max_end: u64,
    coalesced_blocks: Vec<CoalescedBlock>,
    scratch: Vec<u8>,
    block_buf: Vec<u8>,
    staging: Staging,
    /// The ranges the card alone writes, `[from, to)`, sorted and apart
    /// ([`cards_own`]).
    cards_own: Vec<(usize, usize)>,
    /// The heap's named parts ([`regions`]), for the check's report.
    #[cfg(feature = "diagnostics")]
    regions: Vec<Region>,
    /// With the check ([`check_on`]): the heap's bytes as the feed queued
    /// them, from the heap's start.
    #[cfg(feature = "diagnostics")]
    model: Option<Vec<u8>>,
    /// With the check: the differing ranges of lists' reads being followed
    /// to the announcements that cover them.
    #[cfg(feature = "diagnostics")]
    follow: Follow,
}

static FEED: Mutex<Feed> = Mutex::new(Feed {
    heap: None,
    queued: Vec::new(),
    pending_small: Vec::new(),
    pending_min_at: u64::MAX,
    pending_max_end: 0,
    coalesced_blocks: Vec::new(),
    scratch: Vec::new(),
    block_buf: Vec::new(),
    staging: Staging::new("upload memory of the fed graphics heap", uploads_made),
    cards_own: Vec::new(),
    #[cfg(feature = "diagnostics")]
    regions: Vec::new(),
    #[cfg(feature = "diagnostics")]
    model: None,
    #[cfg(feature = "diagnostics")]
    follow: Follow::new(),
});

/// The transient pool's title range `[from, to)` ([`transient_pool`]).
static TRANSIENT: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// The title's transient pool is `[range.0, range.1)` of title memory: the
/// check leaves it out ([`flipped`]).
pub fn transient_pool(range: (usize, usize)) {
    TRANSIENT[0].store(range.0 as u64, Ordering::Relaxed);
    TRANSIENT[1].store(range.1 as u64, Ordering::Relaxed);
}

/// `CMAC_HEAP_CHECK=1` (diagnostics builds): the check of what went up
/// against title memory, at each flip and at each list's submission.
#[cfg(feature = "diagnostics")]
pub(crate) fn check_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    // (2026-12-12).
    *ON.get_or_init(|| std::env::var_os("CMAC_HEAP_CHECK").is_some_and(|v| v.to_str().is_some_and(|s| s.trim() == "1")))
}

fn feed() -> std::sync::MutexGuard<'static, Feed> {
    FEED.lock().unwrap_or_else(|e| e.into_inner())
}

/// Releases idle upload arenas of the feed and of its shards ([`shards`]).
///
/// The arenas go with every lock here let go, by the release thread: each was released
/// under its feed's lock, which the recording threads' copies wait for, on the thread
/// that submits.
pub(crate) fn trim_uploads(finished: u64, now: u64) {
    let mut released = match FEED.try_lock() {
        Ok(mut feed) => feed.staging.trim(finished, now),
        Err(_) => return,
    };
    for shard in shards() {
        if let Ok(mut shard) = shard.try_lock() {
            released.append(&mut shard.staging.trim(finished, now));
        }
    }
    keep::sweep();
    if let Ok(mut sc) = SUBMIT_COALESCE.try_lock() {
        released.append(&mut sc.staging.trim(finished, now));
    }
    if !released.is_empty() {
        tracing::debug!(arenas = released.len(), "fed graphics heap: released idle upload arenas");
        crate::releases::release_each(released, |_| crate::staging::ARENA);
    }
}

/// The heap's title range `[start, end)` once its card buffer is made (0, 0
/// before): asked with no lock. Set once, under the feed's lock.
static RANGE: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Whether copies are queued (asked at every submission).
static QUEUED: AtomicBool = AtomicBool::new(false);

/// The bytes of the copies queued since they last went to the copy queue.
static QUEUED_BYTES: AtomicU64 = AtomicU64::new(0);

#[cfg(test)]
pub(crate) fn queued_bytes() -> u64 {
    QUEUED_BYTES.load(Ordering::Relaxed)
}

/// Queued bytes from which an announcement sends them to the copy queue
/// at once, ahead of the next submission (`crate::host::heap_early`). The
/// card's link to the PC moves some 6 GB/s at best (PCIe 3.0 x8 on a
/// laptop card), and a frame announces some 22-25 MB: sent only with the
/// next submission, a frame's last batch made the graphics queue wait for
/// it, about 5 ms a frame of a 6 GB card's 44. Sent as they come, the copy
/// queue moves them while the title still records and the graphics queue
/// still runs the frame before.
pub(crate) const EARLY_BYTES: u64 = 512 << 10;

/// Whether the queued copies are [`EARLY_BYTES`] or more.
fn early_due(queued: u64) -> bool {
    queued >= early_bytes()
}

/// [`EARLY_BYTES`], or `CMAC_FEED_EARLY_KB` kibibytes where that is set to a
/// number from 64 to 65536 (read once; ours, 2026-12-18): with
/// `CMAC_FEED_EARLY_LIVE` each early send is a list on the copy queue and a
/// fence signal made under the submission lock by a title thread, so fewer
/// and larger sends may be the better trade.
fn early_bytes() -> u64 {
    static BYTES: OnceLock<u64> = OnceLock::new();
    *BYTES.get_or_init(|| {
        match std::env::var("CMAC_FEED_EARLY_KB").ok().and_then(|v| v.trim().parse::<u64>().ok()) {
            Some(kb) if (64..=65536).contains(&kb) => {
                tracing::info!("the fed graphics heap: copies sent early from {kb} KiB queued (CMAC_FEED_EARLY_KB)");
                kb << 10
            }
            _ => EARLY_BYTES,
        }
    })
}

pub(crate) fn try_early(bytes: u64, send: impl FnOnce()) {
    if early_due(bytes) {
        send();
    }
}

/// Since the last frame line: per [`Event`], copies queued and their bytes;
/// then ranges refused (in the card's own memory) and their bytes; ranges
/// dropped before the card buffer was made and their bytes; reads of title
/// memory that faulted and went through the kernel; microseconds the
/// feed's lock was held by announcements.
static COUNTS: [AtomicU64; 2 * EVENTS + 6] = [const { AtomicU64::new(0) }; 2 * EVENTS + 6];
const REFUSED: usize = 2 * EVENTS;
const DROPPED: usize = 2 * EVENTS + 2;
const FAULTED: usize = 2 * EVENTS + 4;
const HELD_US: usize = 2 * EVENTS + 5;

fn count(at: usize, n: u64) {
    COUNTS[at].fetch_add(n, Ordering::Relaxed);
}

/// Upload buffers made for the feed since the start: arenas, buffers of
/// their own; and their bytes.
static MADE: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// [`Staging`]'s note of an upload buffer made.
fn uploads_made(arena: bool, bytes: u64) {
    let i = usize::from(!arena);
    MADE[i].fetch_add(1, Ordering::Relaxed);
    MADE[2 + i].fetch_add(bytes, Ordering::Relaxed);
}

/// Copies `len` bytes of title memory at `src` into `dst` (upload memory
/// of ours). The source lies in the heap's range, which the runtime's views
/// showed whole when the card buffer was made and which stays reserved for
/// the run, so it is read where it is; a fault all the same goes to the
/// kernel's read, and a range the kernel cannot read either is zeros.
fn take(src: usize, dst: *mut u8, len: usize) {
    if crate::safecopy::copy_known(src as *const u8, dst, len) {
        return;
    }
    take_through_kernel(src, dst, len);
}

/// A range [`take`] could not read where it is, through the kernel's read at once:
/// `read_title` would begin with the same guarded copy, and fault a second time, with a
/// shard's lock held where a small write is snapshotted. `dst` may be memory not yet
/// written (a scratch's spare capacity): no slice is made of it, and a read that fails or
/// stops short leaves zeros.
#[cold]
fn take_through_kernel(src: usize, dst: *mut u8, len: usize) {
    count(FAULTED, 1);
    #[cfg(feature = "diagnostics")]
    crate::regions::read_any(src, len);
    if !crate::host::read_through_kernel(src as *const u8, dst, len) {
        // SAFETY: `dst` is `len` writable bytes, of a piece or a scratch only
        // this thread writes now.
        unsafe { std::ptr::write_bytes(dst, 0, len) };
    }
}

/// Appends `len` bytes of title memory at `src` to `scratch`, whose new bytes are not
/// zeroed first; returns where they begin.
#[inline]
fn append_taken(scratch: &mut Vec<u8>, src: usize, len: usize) -> usize {
    let off = scratch.len();
    scratch.reserve(len);
    // SAFETY: `reserve` made room for `len` bytes at `off`, and `take` writes
    // all of them (the bytes, or zeros) before they count.
    unsafe {
        take(src, scratch.as_mut_ptr().add(off), len);
        scratch.set_len(off + len);
    }
    off
}

/// Whether a consecutive queued copy `(arena, offset, at, len)` from the same
/// staging arena buffer can be coalesced into the previous entry `(prev_arena,
/// prev_offset, prev_at, prev_len, prev_pieces)` without introducing any gap.
#[inline]
// (Upstream's; the two spans' parts, 2026-12-08.)
#[allow(clippy::too_many_arguments)]
fn can_coalesce_span(
    prev_arena: Option<usize>,
    prev_offset: u64,
    prev_at: u64,
    prev_len: u64,
    prev_pieces: u32,
    arena: Option<usize>,
    offset: u64,
    at: u64,
    len: u64,
) -> Option<u64> {
    if arena.is_some()
        && prev_arena == arena
        && prev_offset.checked_add(prev_len) == Some(offset)
        && prev_at.checked_add(prev_len) == Some(at)
        && prev_pieces < u32::MAX
    {
        prev_len.checked_add(len)
    } else {
        None
    }
}

impl Feed {
    fn reset_pending_bounds(&mut self) {
        self.pending_min_at = u64::MAX;
        self.pending_max_end = 0;
    }

    fn recompute_pending_bounds(&mut self) {
        self.reset_pending_bounds();
        for w in &self.pending_small {
            self.pending_min_at = self.pending_min_at.min(w.at);
            self.pending_max_end = self.pending_max_end.max(w.at + u64::from(w.len));
        }
    }

    /// Flushes `pending_small` into `self.queued` as coalesced sequential
    /// upload-staging writes. Returns `Err(want)` if upload staging needs a new
    /// buffer; remaining blocks stay in `pending_small` to resume on retry.
    fn flush_pending(&mut self, made: &mut Option<Made>) -> Result<(), Want> {
        if self.pending_small.is_empty() {
            return Ok(());
        }
        let Some(heap) = &self.heap else {
            self.pending_small.clear();
            self.reset_pending_bounds();
            self.scratch.clear();
            return Ok(());
        };
        let heap_start = heap.start;
        let check_active = {
            #[cfg(feature = "diagnostics")]
            {
                self.model.is_some()
            }
            #[cfg(not(feature = "diagnostics"))]
            {
                false
            }
        };
        // Keep gap bridging disabled while `cards_own` is empty (before the first
        // frame-heap flip registers GPU-written heaps 4 & 5) or when CMAC_HEAP_CHECK=1 is
        // active, so CPU-side gap reads can never overwrite GPU-owned ranges.
        let max_gap = if self.cards_own.is_empty() || check_active { 0 } else { coalesce_gap() };
        let mut writes = std::mem::take(&mut self.pending_small);
        let mut blocks = std::mem::take(&mut self.coalesced_blocks);
        coalesce_spans_into(
            &mut writes,
            heap_start,
            &self.cards_own,
            max_gap,
            MAX_SPAN_BYTES,
            MAX_BRIDGED_GAP_BYTES,
            &mut blocks,
        );
        for block in &blocks {
            let block_len = (block.end - block.start) as usize;
            let Piece { buffer, offset, data, arena } = match self.staging.cut_from(block_len as u64, made) {
                Ok(p) => p,
                Err(want) => {
                    // Keep remaining un-flushed writes in `pending_small` so
                    // retrying after `want.make()` emits them in exact order.
                    retain_unflushed_writes(&mut writes, block.first);
                    self.pending_small = writes;
                    self.recompute_pending_bounds();
                    blocks.clear();
                    self.coalesced_blocks = blocks;
                    return Err(want);
                }
            };
            let group = &mut writes[block.first..block.first + block.count];
            if !block.has_overlap {
                // Non-overlapping writes are already sorted by `w.at`: stream
                // strictly sequentially into write-combined upload memory.
                let mut cursor = block.start;
                for w in group.iter() {
                    if w.at > cursor {
                        let gap_len = (w.at - cursor) as usize;
                        let dst_off = (cursor - block.start) as usize;
                        // SAFETY: `data` is mapped upload memory of `block_len` bytes,
                        // written sequentially left-to-right.
                        take(heap_start + cursor as usize, unsafe { data.add(dst_off) }, gap_len);
                    }
                    let dst_off = (w.at - block.start) as usize;
                    let len = w.len as usize;
                    // SAFETY: `data` is mapped upload memory of `block_len` bytes,
                    // written sequentially left-to-right.
                    unsafe {
                        std::ptr::copy_nonoverlapping(self.scratch.as_ptr().add(w.scratch_off as usize), data.add(dst_off), len);
                    }
                    cursor = w.at + u64::from(w.len);
                }
            } else {
                assemble_block(block.start, block.end, group, &self.scratch, &mut self.block_buf, |gap_at, dst| {
                    take(heap_start + gap_at as usize, dst.as_mut_ptr(), dst.len());
                });
                // SAFETY: `data` is mapped upload memory of `block_len` bytes,
                // written sequentially in one burst.
                unsafe {
                    std::ptr::copy_nonoverlapping(self.block_buf.as_ptr(), data, block_len);
                }
            }
            self.push_queued(buffer, offset, arena, block.start, block_len as u64);
        }
        writes.clear();
        if writes.capacity() > 65536 {
            writes.shrink_to(65536);
        }
        self.pending_small = writes;
        self.reset_pending_bounds();
        blocks.clear();
        if blocks.capacity() > 65536 {
            blocks.shrink_to(65536);
        }
        self.coalesced_blocks = blocks;
        self.scratch.clear();
        if self.scratch.capacity() > SCRATCH_CAP {
            self.scratch.shrink_to(SCRATCH_CAP / 2);
        }
        if self.block_buf.capacity() > MAX_SPAN_BYTES as usize {
            self.block_buf.clear();
            self.block_buf.shrink_to(65536);
        }
        Ok(())
    }

    /// Appends a queued copy, coalescing with the previous entry when both
    /// come from the same staging arena and touch contiguously in both upload
    /// offset and card-buffer destination.
    fn push_queued(&mut self, buffer: ID3D12Resource, offset: u64, arena: Option<usize>, at: u64, len: u64) {
        QUEUED_BYTES.fetch_add(len, Ordering::Relaxed);
        let seq = next_seq();
        let merged = merge_if_next(&mut self.queued, seq, |q| last_seq(q.seq, q.pieces), |prev| {
            if prev.buffer == buffer
                && let Some(merged_len) =
                    can_coalesce_span(prev.arena, prev.offset, prev.at, prev.len, prev.pieces, arena, offset, at, len)
            {
                prev.len = merged_len;
                prev.pieces += 1;
                true
            } else {
                false
            }
        });
        if merged {
            return;
        }
        let was_empty = self.queued.is_empty();
        self.queued.push(Queued { seq, buffer, offset, arena, at, len, pieces: 1 });
        if was_empty {
            QUEUED.store(true, Ordering::Release);
        }
    }

    /// Title bytes `[from, to)` of the heap into upload memory, and their
    /// copy queued, in this one section of the feed's lock. `made`: upload
    /// memory made for this range's [`Want`] with the lock let go, taken
    /// first; what of it is not used stays there for the caller to drop
    /// with the lock let go. `Err`: the range needs upload memory not yet
    /// made, and nothing was taken or queued.
    ///
    /// `defer`: where given, the bytes are not taken here but left for the
    /// caller to take with the lock let go ([`Pending::take`]), one writer
    /// counted in the queue's generation until then ([`WRITING`]); the
    /// submission that takes the copy waits for it ([`writers_done`]).
    fn queue(
        &mut self,
        start: usize,
        from: usize,
        to: usize,
        made: &mut Option<Made>,
        defer: Option<&mut Vec<Pending>>,
    ) -> Result<(), Want> {
        let byte_len = to - from;
        debug_assert!(byte_len > 0);
        // One kept is numbered when it is flushed, after copies a shard numbered since
        // its bytes were taken, and would land on the card behind them with older bytes.
        // With the shards on, the feed's own way is taken only by an announcement that
        // met the heap's fill, and its copy is numbered at once below.
        if coalesce_on() && byte_len <= SMALL_MAX && !sharded() {
            if pending_over_cap(self.pending_small.len(), self.scratch.len(), byte_len) {
                self.flush_pending(made)?;
            }
            let scratch_off = self.scratch.len();
            self.scratch.resize(scratch_off + byte_len, 0);
            // SAFETY: `scratch` is normal cached RAM of length `scratch_off + byte_len`.
            take(from, unsafe { self.scratch.as_mut_ptr().add(scratch_off) }, byte_len);
            #[cfg(feature = "diagnostics")]
            if let Some(model) = &mut self.model {
                model[from - start..to - start].copy_from_slice(&self.scratch[scratch_off..scratch_off + byte_len]);
            }
            let at = (from - start) as u64;
            self.pending_min_at = self.pending_min_at.min(at);
            self.pending_max_end = self.pending_max_end.max(at + byte_len as u64);
            self.pending_small.push(SmallWrite {
                at,
                scratch_off: scratch_off as u32,
                len: byte_len as u32,
            });
            if self.pending_small.len() == 1 {
                QUEUED.store(true, Ordering::Release);
            }
            return Ok(());
        }
        // Preserve strict chronological ordering only when the direct large
        // write overlaps or lies within a bridgeable gap of buffered writes.
        let rel_from = (from - start) as u64;
        let rel_to = (to - start) as u64;
        let pad = if self.cards_own.is_empty() { 0 } else { coalesce_gap() };
        if !self.pending_small.is_empty()
            && pending_conflicts(
                &self.pending_small,
                self.pending_min_at,
                self.pending_max_end,
                rel_from,
                rel_to,
                pad,
            )
        {
            self.flush_pending(made)?;
        }
        let len = byte_len as u64;
        let Piece { buffer, offset, data, arena } = self.staging.cut_from(len, made)?;
        // With the check: taken into the model, and from there into the
        // upload memory (write-combined: not read back).
        #[cfg(feature = "diagnostics")]
        if let Some(model) = &mut self.model {
            let beside = &mut model[from - start..to - start];
            take(from, beside.as_mut_ptr(), byte_len);
            // SAFETY: `data` is mapped upload memory of `byte_len` bytes,
            // apart from the model.
            unsafe { std::ptr::copy_nonoverlapping(beside.as_ptr(), data, byte_len) };
            self.push_queued(buffer, offset, arena, (from - start) as u64, len);
            return Ok(());
        }
        match defer {
            Some(pending) if outside_lock() => {
                let generation = GENERATION.load(Ordering::Relaxed) & 1;
                WRITING[generation].fetch_add(1, Ordering::AcqRel);
                pending.push(Pending { src: from, dst: data, len: byte_len, writer: &WRITING[generation] });
            }
            _ => take(from, data, byte_len),
        }
        self.push_queued(buffer, offset, arena, (from - start) as u64, len);
        Ok(())
    }
}

// The shards' small writes and their coalescing at a submission are the own, marked where
// they stand.

/// The order of every copy queued, across the feed and its shards.
static SEQ: AtomicU64 = AtomicU64::new(0);

fn next_seq() -> u64 {
    SEQ.fetch_add(1, Ordering::Relaxed)
}

/// The number of the last copy merged into a queued copy numbered `seq` that
/// holds `pieces` copies: merges take consecutive numbers (see
/// [`merge_if_next`]), so a copy of three pieces numbered 7 ends at 9.
fn last_seq(seq: u64, pieces: u32) -> u64 {
    seq + u64::from(pieces.max(1)) - 1
}

/// Merges a copy numbered `seq` into `queue`'s last copy (`merge`, which
/// changes it only when it returns true) when `seq` directly follows the
/// last number merged into that copy (`seq_of`, see [`last_seq`]): a merged
/// copy keeps the earlier number, so it may merge only
/// when no copy anywhere was numbered between the two. `seq` must be taken
/// with [`next_seq`] before the call, not read from [`SEQ`]: the reservation is
/// one atomic step in the counter's order, where a load could miss a number
/// another shard took just before and let a later copy jump ahead of it.
/// False when not merged; the caller then queues the copy under `seq`.
fn merge_if_next<T>(queue: &mut [T], seq: u64, seq_of: impl Fn(&T) -> u64, merge: impl FnOnce(&mut T) -> bool) -> bool {
    match queue.last_mut() {
        Some(prev) if seq_of(prev) + 1 == seq => merge(prev),
        _ => false,
    }
}

// --------------------------------------------------------------------------- Shards.
// Each title thread announces through one shard of its own choosing (round robin at its
// first announcement): a lock, upload memory and a queue of its own, so ~14 title job
// threads announcing thousands of ranges a frame do not all take one lock. Copies carry a
// number from one counter ([`SEQ`]); a submission takes every shard's queue with all
// shards held and sends the copies in that number's order, so a later copy of the same
// bytes still lands later. The heap's range and the card's own ranges are read without
// the feed's lock ([`RANGE`], [`CARDS_OWN`]). Shards made (8, the count every A/B on
// #2837 ran with).
const SHARDS_MADE: usize = 8;
// ---------------------------------------------------------------------------

struct Shard {
    staging: Staging,
    queued: Vec<Queued>,
    /// Empty with `CMAC_HEAP_SHARD_COALESCE=0` ([`shard_coalesce_on`]).
    pending_small: Vec<ShardedSmallWrite>,
    /// The snapshotted bytes of `pending_small`, in the order taken.
    scratch: Vec<u8>,
    /// [`COUNTS`] of this shard's announcements, counted under its lock
    /// (one shared array took two contended atomic adds a range) and taken
    /// into the frame line ([`line`]).
    counts: [u64; 2 * EVENTS + 6],
}

impl Shard {
    fn new() -> Self {
        Self {
            staging: Staging::new("upload memory of the fed graphics heap", uploads_made),
            queued: Vec::new(),
            pending_small: Vec::new(),
            scratch: Vec::new(),
            counts: [0; 2 * EVENTS + 6],
        }
    }

    /// Ours: its number is taken before its bytes are read, as the direct way
    /// ([`stage_pieces`]) does. And the writes kept are bounded by count too, as the
    /// feed's are (2026-12-10). False where the shard is full: the caller stages the
    /// write, this lock still held.
    #[inline]
    fn snapshot(&mut self, index: usize, start: usize, from: usize, len: usize, event: Event) -> bool {
        self.snapshot_with(index, start, from, len, event, |scratch| append_taken(scratch, from, len))
    }

    /// [`Shard::snapshot`] with the read of the title's bytes given: it appends
    /// `len` bytes to the scratch and returns where they begin.
    #[inline]
    fn snapshot_with(
        &mut self,
        index: usize,
        start: usize,
        from: usize,
        len: usize,
        event: Event,
        append: impl FnOnce(&mut Vec<u8>) -> usize,
    ) -> bool {
        debug_assert!(len <= SMALL_MAX);
        if self.scratch.len() + len > SHARD_SCRATCH_CAP || self.pending_small.len() >= MAX_PENDING_WRITES {
            return false;
        }
        let seq = next_seq();
        let scratch_off = append(&mut self.scratch);
        debug_assert_eq!(scratch_off + len, self.scratch.len());
        self.pending_small.push(ShardedSmallWrite {
            at: (from - start) as u64,
            seq,
            scratch_off: scratch_off as u32,
            len: len as u16,
            shard: index as u8,
        });
        self.counts[2 * event as usize] += 1;
        self.counts[2 * event as usize + 1] += len as u64;
        true
    }

    /// Title bytes `[from, from + byte_len)` of the heap numbered and queued from upload
    /// memory (`made` first, as in [`Feed::queue`]). The caller takes the bytes there
    /// ([`Pending::take`]) with this shard's lock let go. `Err`: upload memory is wanted,
    /// and nothing was queued.
    fn stage(
        &mut self,
        index: usize,
        start: usize,
        from: usize,
        byte_len: usize,
        event: Event,
        made: &mut Option<Made>,
    ) -> Result<Pending, Want> {
        let Piece { buffer, offset, data, arena } = self.staging.cut_from(byte_len as u64, made)?;
        let writer = &SHARD_WRITING[index].0[GENERATION.load(Ordering::Relaxed) & 1];
        writer.fetch_add(1, Ordering::AcqRel);
        let (at, len) = ((from - start) as u64, byte_len as u64);
        // Counted toward an early send as the feed's own queue counts them.
        QUEUED_BYTES.fetch_add(len, Ordering::Relaxed);
        // Merged into this shard's last copy as `Feed::push_queued` merges (see
        // `merge_if_next`). A copy still in this queue was queued in this
        // generation (a submission takes the queue and moves the generation with
        // this lock held).
        let seq = next_seq();
        let merged = merge_if_next(&mut self.queued, seq, |q| last_seq(q.seq, q.pieces), |prev| {
            if prev.buffer == buffer
                && let Some(merged) =
                    can_coalesce_span(prev.arena, prev.offset, prev.at, prev.len, prev.pieces, arena, offset, at, len)
            {
                prev.len = merged;
                prev.pieces += 1;
                true
            } else {
                false
            }
        });
        if !merged {
            self.queued.push(Queued { seq, buffer, offset, arena, at, len, pieces: 1 });
        }
        self.counts[2 * event as usize] += 1;
        self.counts[2 * event as usize + 1] += len;
        Ok(Pending { src: from, dst: data, len: byte_len, writer })
    }

    /// The `runs` of an announcement that the card does not hold (heap offsets),
    /// numbered and queued as [`Shard::stage`] does one range, all from one cut
    /// of upload memory, where they lie one behind the other. The caller takes
    /// their bytes ([`PendingRuns::take`]) with this shard's lock let go.
    /// (`CMAC_HEAP_SAME`, 2026-12-25.)
    fn stage_runs(
        &mut self,
        index: usize,
        same: &direct::Same,
        runs: &direct::Runs,
        event: Event,
        made: &mut Option<Made>,
    ) -> Result<PendingRuns, Want> {
        let bytes: usize = runs.iter().map(|&(from, to)| to - from).sum();
        let Piece { buffer, offset, data, arena } = self.staging.cut_from(bytes as u64, made)?;
        let writer = &SHARD_WRITING[index].0[GENERATION.load(Ordering::Relaxed) & 1];
        writer.fetch_add(1, Ordering::AcqRel);
        QUEUED_BYTES.fetch_add(bytes as u64, Ordering::Relaxed);
        let mut offset = offset;
        for (n, &(from, to)) in runs.iter().enumerate() {
            let len = (to - from) as u64;
            self.queued.push(Queued {
                seq: next_seq(),
                buffer: buffer.clone(),
                offset,
                arena,
                at: from as u64,
                len,
                pieces: u32::from(n == 0),
            });
            offset += len;
        }
        self.counts[2 * event as usize] += 1;
        self.counts[2 * event as usize + 1] += bytes as u64;
        Ok(PendingRuns { ticket: same.queued(runs), runs: runs.clone(), dst: data, writer })
    }
}

/// `CMAC_HEAP_SHORT_LOCKS` (on unless `0`/`off`/`false`/`no`): a submission lets go of
/// each shard as soon as that shard's queue is detached ([`take_all`]), so its title
/// threads announce again while the other shards are drained. `0`: every shard is held
/// until all are, as before 2026-12-22. Another port has it with no switch. What reaches
/// the card is the same either way.
fn short_locks() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::perf_flags::env_bool(&ON, "CMAC_HEAP_SHORT_LOCKS", "a submission lets go of each of the fed graphics heap's shards once it is drained")
}

fn shard_coalesce_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    coalesce_on()
        && crate::perf_flags::env_bool(
            &ON,
            "CMAC_HEAP_SHARD_COALESCE",
            "the fed graphics heap's shards coalesce their small writes at a submission",
        )
}

#[derive(Default)]
struct Coalesce {
    /// The small writes taken from every shard, then those of them that meet
    /// no large copy of the submission.
    writes: Vec<ShardedSmallWrite>,
    /// Those that meet one ([`partition_overlapping_small_writes`]).
    overlap_writes: Vec<ShardedSmallWrite>,
    /// The shards' scratch buffers as taken, by shard: the bytes of `writes`.
    scratch_pool: Vec<Vec<u8>>,
    blocks: Vec<CoalescedBlock>,
    block_buf: Vec<u8>,
    /// The ranges no bridged gap may cross ([`build_skip_ranges`]).
    skip_ranges: Vec<(usize, usize)>,
    /// The numbers of the large copies that small writes meet.
    conflict_seqs: Vec<u64>,
    clusters: Vec<Cluster>,
    /// The small writes that had no upload memory, as card ranges (offset,
    /// length) without the gaps between them: they go up with the next
    /// submission ([`retake`]). Kept past [`coalesce_done`] (2026-12-22).
    lost: Vec<(u64, u64)>,
}

/// The submission's side of the shards' small writes: the upload memory their
/// coalesced copies are cut from, and the card's own ranges as last read.
/// Behind a lock of its own, taken by the submitting thread alone (and tried
/// by [`trim_uploads`]).
struct SubmitCoalescer {
    staging: Staging,
    coalesce: Coalesce,
    cards_own_gen: u64,
    cards_own: Option<Arc<Vec<(usize, usize)>>>,
}

static SUBMIT_COALESCE: Mutex<SubmitCoalescer> = Mutex::new(SubmitCoalescer {
    staging: Staging::new("upload memory of the fed graphics heap (coalesced)", uploads_made),
    coalesce: Coalesce {
        writes: Vec::new(),
        overlap_writes: Vec::new(),
        scratch_pool: Vec::new(),
        blocks: Vec::new(),
        block_buf: Vec::new(),
        skip_ranges: Vec::new(),
        conflict_seqs: Vec::new(),
        clusters: Vec::new(),
        lost: Vec::new(),
    },
    cards_own_gen: 0,
    cards_own: None,
});

/// A gap read is title memory as it is at the submission, so it must not land on bytes
/// another copy of the same submission carries (2026-12-10).
#[allow(clippy::too_many_arguments)]
fn build_skip_ranges<'a, Q>(
    cards_own: &'a [(usize, usize)],
    heap_start: usize,
    larges: &[Q],
    span_of: impl Fn(&Q) -> (u64, u64, u64),
    extra: &[ShardedSmallWrite],
    bounds: (u64, u64),
    max_gap: u64,
    out: &'a mut Vec<(usize, usize)>,
) -> &'a [(usize, usize)] {
    out.clear();
    if max_gap == 0 {
        return cards_own;
    }
    let lo = bounds.0.saturating_sub(max_gap);
    let hi = bounds.1.saturating_add(max_gap);
    let larges = larges.iter().map(|q| {
        let (_, at, len) = span_of(q);
        (at, len)
    });
    for (at, len) in larges.chain(extra.iter().map(|w| (w.at, u64::from(w.len)))) {
        if at >= hi || at.saturating_add(len) <= lo {
            continue;
        }
        let a = heap_start.saturating_add(at as usize);
        let b = a.saturating_add(len as usize);
        if a < b {
            out.push((a, b));
        }
    }
    if out.is_empty() {
        return cards_own;
    }
    out.extend_from_slice(cards_own);
    out.sort_unstable();
    let mut write = 0usize;
    for read in 1..out.len() {
        let (a, b) = out[read];
        if a <= out[write].1 {
            out[write].1 = out[write].1.max(b);
        } else {
            write += 1;
            out[write] = (a, b);
        }
    }
    out.truncate(write + 1);
    out
}

/// The lowest card offset of `writes` and their highest end; an empty range
/// (from `u64::MAX`) for none.
fn small_bounds(writes: &[ShardedSmallWrite]) -> (u64, u64) {
    writes.iter().fold((u64::MAX, 0), |(lo, hi), w| (lo.min(w.at), hi.max(w.at + u64::from(w.len))))
}

/// A run of small writes, sorted by where they go, each beginning inside the
/// bytes of those before it: `[lo, hi)` is all theirs, with no hole.
#[derive(Clone, Copy, Debug)]
struct Cluster {
    lo: u64,
    hi: u64,
    first: usize,
    count: usize,
    /// Whether a large copy meets it: it goes to the overlapping writes whole.
    moved: bool,
}

/// - `writes` keeps those whose bytes no large copy (`larges`) and no write
///   moved to `overlap_out` shares: their order against everything else does
///   not matter, so they coalesce in one pass ([`coalesce_into`]).
/// - `overlap_out` takes those that share bytes with a large copy, and those
///   that share bytes with one taken (and so on); `conflict_seqs` the numbers
///   of the large copies met, sorted: the overlapping writes are sent between
///   them in number order.
///
/// Here the writes are sorted once and cut into [`Cluster`]s, and each large copy finds
/// the clusters it meets by bisection; the outcome is the same, in a time that does not
/// grow with writes times copies.
///
/// `bounds` ([`small_bounds`]) tells the copies that lie apart from every small write;
/// one copy alone is held against each write; and where every copy left covers them all,
/// they all move. True when what stays in `writes` was sorted, by where it goes and then
/// by number, so that the coalescer does not sort it again (2026-12-22).
fn partition_overlapping_small_writes<Q>(
    larges: &[Q],
    span_of: impl Fn(&Q) -> (u64, u64, u64),
    bounds: (u64, u64),
    writes: &mut Vec<ShardedSmallWrite>,
    clusters: &mut Vec<Cluster>,
    overlap_out: &mut Vec<ShardedSmallWrite>,
    conflict_seqs: &mut Vec<u64>,
) -> bool {
    overlap_out.clear();
    conflict_seqs.clear();
    clusters.clear();
    if larges.is_empty() || writes.is_empty() {
        return false;
    }
    // The large copies that lie on the small writes' range: number, from, to.
    let near = || {
        larges.iter().map(|q| span_of(q)).filter_map(|(seq, at, len)| {
            let end = at.saturating_add(len);
            (at < end && at < bounds.1 && end > bounds.0).then_some((seq, at, end))
        })
    };
    let mut some = near();
    let Some((_, lo, hi)) = some.next() else { return false };
    if some.next().is_none() && !writes.iter().any(|w| w.at < hi && w.at + u64::from(w.len) > lo) {
        return false;
    }
    if near().all(|(_, lo, hi)| lo <= bounds.0 && hi >= bounds.1) {
        conflict_seqs.extend(near().map(|(seq, ..)| seq));
        conflict_seqs.sort_unstable();
        conflict_seqs.dedup();
        std::mem::swap(writes, overlap_out);
        return false;
    }
    writes.sort_unstable_by_key(|w| (w.at, w.seq));
    for (i, w) in writes.iter().enumerate() {
        let end = w.at + u64::from(w.len);
        match clusters.last_mut() {
            Some(c) if w.at < c.hi => {
                c.hi = c.hi.max(end);
                c.count += 1;
            }
            _ => clusters.push(Cluster { lo: w.at, hi: end, first: i, count: 1, moved: false }),
        }
    }
    for (seq, lo, hi) in near() {
        // A cluster has no hole, so a large copy that meets its range meets
        // one of its writes.
        let mut i = clusters.partition_point(|c| c.hi <= lo);
        let mut met = false;
        while let Some(c) = clusters.get_mut(i) {
            if c.lo >= hi {
                break;
            }
            c.moved = true;
            met = true;
            i += 1;
        }
        if met {
            conflict_seqs.push(seq);
        }
    }
    if conflict_seqs.is_empty() {
        return true;
    }
    conflict_seqs.sort_unstable();
    conflict_seqs.dedup();
    let mut kept = 0usize;
    for c in clusters.iter() {
        let range = c.first..c.first + c.count;
        if c.moved {
            overlap_out.extend_from_slice(&writes[range]);
        } else {
            writes.copy_within(range, kept);
            kept += c.count;
        }
    }
    writes.truncate(kept);
    true
}

/// Each block of [`coalesce_spans_into`] is one copy: `emit` is given its number (the
/// highest of its writes), its card offset and its length, and says where its bytes go
/// (`None`: no upload memory, and the rest of `writes` does not go up now: their card
/// ranges go into `lost`, for [`retake`]); the snapshots are then written there, a later
/// one over an earlier one, and each bridged gap is read from title memory (`read_gap`:
/// title address, where to, bytes). Ours: the upload memory and the read of title memory
/// are the caller's, so the tests run this very code over plain memory (2026-12-10).
/// `sorted`: `writes` is sorted as the coalescer sorts it.
#[allow(clippy::too_many_arguments)]
fn flush_sharded_batch(
    writes: &mut [ShardedSmallWrite],
    sorted: bool,
    scratches: &[Vec<u8>],
    heap_start: usize,
    barriers: &[(usize, usize)],
    max_gap: u64,
    blocks: &mut Vec<CoalescedBlock>,
    block_buf: &mut Vec<u8>,
    lost: &mut Vec<(u64, u64)>,
    read_gap: &mut dyn FnMut(usize, *mut u8, usize),
    emit: &mut dyn FnMut(u64, u64, usize) -> Option<*mut u8>,
) {
    if writes.is_empty() {
        return;
    }
    if sorted {
        coalesce_spans_sorted_into(writes, heap_start, barriers, max_gap, MAX_SPAN_BYTES, MAX_BRIDGED_GAP_BYTES, blocks);
    } else {
        coalesce_spans_into(writes, heap_start, barriers, max_gap, MAX_SPAN_BYTES, MAX_BRIDGED_GAP_BYTES, blocks);
    }
    for (i, block) in blocks.iter().enumerate() {
        let block_len = (block.end - block.start) as usize;
        let group = &mut writes[block.first..block.first + block.count];
        let block_seq = group.iter().map(|w| w.seq).max().unwrap_or(0);
        let Some(data) = emit(block_seq, block.start, block_len) else {
            // Each write's own range, cut to its block (the blocks of a split chain share
            // their writes), and no bridged gap (2026-12-22).
            for b in &blocks[i..] {
                for w in &writes[b.first..b.first + b.count] {
                    let (from, to) = (w.at.max(b.start), (w.at + u64::from(w.len)).min(b.end));
                    if from < to {
                        lost.push((from, to - from));
                    }
                }
            }
            break;
        };
        if !block.has_overlap {
            // Writes that share no byte are sorted by where they go: written
            // one after the other into the (write-combined) upload memory.
            let mut cursor = block.start;
            for w in group.iter() {
                if w.at > cursor {
                    let gap_len = (w.at - cursor) as usize;
                    let dst_off = (cursor - block.start) as usize;
                    // SAFETY: `data` is `block_len` bytes; the gap lies in the block.
                    read_gap(heap_start + cursor as usize, unsafe { data.add(dst_off) }, gap_len);
                }
                let dst_off = (w.at - block.start) as usize;
                let len = usize::from(w.len);
                let src = &scratches[usize::from(w.shard)][w.scratch_off as usize..w.scratch_off as usize + len];
                // SAFETY: `data` is `block_len` bytes and the write lies in the
                // block; `src` is a shard's snapshot, apart from it.
                unsafe { std::ptr::copy_nonoverlapping(src.as_ptr(), data.add(dst_off), len) };
                cursor = w.at + u64::from(w.len);
            }
        } else {
            assemble_block_with(
                block.start,
                block.end,
                group,
                block_buf,
                |w| {
                    let off = w.scratch_off as usize;
                    &scratches[usize::from(w.shard)][off..off + usize::from(w.len)]
                },
                |gap_at, dst| read_gap(heap_start + gap_at as usize, dst.as_mut_ptr(), dst.len()),
            );
            // SAFETY: `data` is `block_len` bytes, as `block_buf` now is.
            unsafe { std::ptr::copy_nonoverlapping(block_buf.as_ptr(), data, block_len) };
        }
    }
    blocks.clear();
}

/// Why the card ends with the same bytes as if every write were a copy of
/// its own, sent in number order:
/// - A small write that shares bytes with no large copy, and with no small
///   write that does, shares bytes with nothing else in `queued`, whatever
///   the order. Such writes are coalesced in one pass, a later one over an
///   earlier one inside a block, and a gap between two of them is bridged
///   only where no large copy and no other small write of the submission
///   lies ([`build_skip_ranges`]) and the card owns none of it.
/// - The others ([`partition_overlapping_small_writes`]) are cut at the
///   numbers of the large copies they meet. Between two such numbers they
///   are coalesced with no gap bridged, so a block holds small writes' bytes
///   only and its number (the highest of its writes) lies between the same
///   two; `queued` is then sorted by number again.
///
/// `span_of`: a copy's number, card offset and length. `emit` makes the
/// copy of a block (number, card offset, length) and says where its bytes
/// go; `read_gap` reads title memory (address, where to, bytes). Ours: one
/// function over any copy type, so the tests hold it against the plain
/// order (2026-12-10).
#[allow(clippy::too_many_arguments)]
fn coalesce_into<Q>(
    c: &mut Coalesce,
    queued: &mut Vec<Q>,
    span_of: impl Fn(&Q) -> (u64, u64, u64) + Copy,
    heap_start: usize,
    cards_own: &[(usize, usize)],
    max_gap: u64,
    read_gap: &mut dyn FnMut(usize, *mut u8, usize),
    emit: &mut dyn FnMut(u64, u64, usize) -> Option<(Q, *mut u8)>,
) {
    let Coalesce { writes, overlap_writes, scratch_pool, blocks, block_buf, skip_ranges, conflict_seqs, clusters, lost } = c;
    if writes.is_empty() {
        return;
    }
    let larges = queued.len();
    // (Asked for only beside a large copy.)
    let bounds = if larges == 0 { (0, 0) } else { small_bounds(writes) };
    let sorted = partition_overlapping_small_writes(queued, span_of, bounds, writes, clusters, overlap_writes, conflict_seqs);
    if !writes.is_empty() {
        let barriers = if larges == 0 {
            cards_own
        } else {
            build_skip_ranges(cards_own, heap_start, &queued[..larges], span_of, overlap_writes, bounds, max_gap, skip_ranges)
        };
        flush_sharded_batch(writes, sorted, scratch_pool, heap_start, barriers, max_gap, blocks, block_buf, lost, read_gap, &mut |seq, at, len| {
            let (copy, data) = emit(seq, at, len)?;
            queued.push(copy);
            Some(data)
        });
    }
    if !overlap_writes.is_empty() {
        overlap_writes.sort_unstable_by_key(|w| w.seq);
        let mut cursor = 0usize;
        let ends = conflict_seqs.iter().copied().chain(std::iter::once(u64::MAX));
        for boundary in ends {
            let split = cursor + overlap_writes[cursor..].partition_point(|w| w.seq < boundary);
            flush_sharded_batch(
                &mut overlap_writes[cursor..split],
                false,
                scratch_pool,
                heap_start,
                &[],
                0,
                blocks,
                block_buf,
                lost,
                read_gap,
                &mut |seq, at, len| {
                    let (copy, data) = emit(seq, at, len)?;
                    queued.push(copy);
                    Some(data)
                },
            );
            cursor = split;
        }
        queued.sort_unstable_by_key(|q| span_of(q).0);
        overlap_writes.clear();
    }
    writes.clear();
    conflict_seqs.clear();
}

/// What [`coalesce_into`] kept is let go or cut back for the next submission.
fn coalesce_done(c: &mut Coalesce) {
    c.writes.clear();
    if c.writes.capacity() > 65536 {
        c.writes.shrink_to(65536);
    }
    for buf in c.scratch_pool.iter_mut() {
        buf.clear();
        if buf.capacity() > SHARD_SCRATCH_CAP {
            buf.shrink_to(SHARD_SCRATCH_CAP / 2);
        }
    }
    if c.block_buf.capacity() > MAX_SPAN_BYTES as usize {
        c.block_buf.clear();
        c.block_buf.shrink_to(65536);
    }
}

/// The most bytes of lost small writes one submission reads again
/// ([`retake`]); the rest waits for the next. Ours (2026-12-22): it bounds the
/// submission's pause, and a snapshot's offset stays far inside its `u32`.
const RETAKE_MOST: usize = 16 << 20;

/// `ranges` (start, length) sorted, those that meet as one.
fn join(ranges: &mut Vec<(u64, u64)>) {
    ranges.sort_unstable();
    let mut joined = 0usize;
    for i in 0..ranges.len() {
        let (at, len) = ranges[i];
        if joined > 0 && at <= ranges[joined - 1].0 + ranges[joined - 1].1 {
            let last = &mut ranges[joined - 1];
            last.1 = last.1.max(at + len - last.0);
        } else {
            ranges[joined] = (at, len);
            joined += 1;
        }
    }
    ranges.truncate(joined);
}

// ------------------------------------------------------------------------ What had no
// upload memory (2026-12-30). An announcement refused some was dropped from there on: the
// card kept the bytes before it until the title announced them again. Its rest is noted now
// and announced again, by the layer, as any other range would be: with the title's bytes
// as they are then, and none of an announcement of its own that came since is put back.

/// When small writes that had none ([`Coalesce::lost`]) are read again, and when the
/// ranges below are announced again.
static LOST: Gate = Gate::new("small writes of the title's graphics heap");
static OWED: Gate = Gate::new("ranges of the title's graphics heap");

/// Those ranges: title address and bytes.
static REST: Mutex<Vec<(u64, u64)>> = Mutex::new(Vec::new());

/// The most bytes announced again at a time: a smaller buffer is more easily had.
const REST_MOST: u64 = 4 << 20;
/// More ranges than this are joined where they meet.
const JOIN_OVER: usize = 256;

thread_local! {
    /// How often this thread noted a rest ([`owe`]).
    static OWED_HERE: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// No upload memory could be made for title memory `[from, to)`, announced now: it is
/// announced again later ([`announce_again`]). The caller holds no lock of the feed's.
fn owe(from: usize, to: usize) {
    no_upload_memory();
    OWED_HERE.with(|n| n.set(n.get() + 1));
    let mut rest = REST.lock().unwrap_or_else(|e| e.into_inner());
    rest.push((from as u64, (to - from) as u64));
    if rest.len() > JOIN_OVER {
        join(&mut rest);
    }
    OWED.refused(rest.len());
    // (A submission looks only when told that something waits.)
    publish_queued();
}

/// Before a submission takes what is queued: as many ranges of [`REST`] announced again as
/// the gate lets through, by `announce` (title address, bytes).
fn announce_again(announce: impl Fn(usize, usize)) {
    for _ in 0..OWED.due() {
        let (at, len) = {
            let mut rest = REST.lock().unwrap_or_else(|e| e.into_inner());
            if rest.is_empty() {
                OWED.left(0);
                return;
            }
            // (The oldest: one refused again goes behind the others.)
            let (at, len) = rest.remove(0);
            if len > REST_MOST {
                rest.push((at + REST_MOST, len - REST_MOST));
            }
            (at, len.min(REST_MOST))
        };
        let before = OWED_HERE.with(std::cell::Cell::get);
        announce(at as usize, len as usize);
        let up = OWED_HERE.with(std::cell::Cell::get) == before;
        let rest = REST.lock().unwrap_or_else(|e| e.into_inner());
        OWED.tried(up, rest.len());
        if !up {
            return;
        }
    }
}

/// What the card owns by now (`cards_own`) is left out. Ours: the ranges are joined
/// first, so bytes lost twice are read once and the list cannot outgrow the heap; at most
/// [`RETAKE_MOST`] bytes are read, the rest stays in `lost`; and the read of title memory
/// is the caller's (`read`: title address, where to, bytes), as [`flush_sharded_batch`]'s
/// is (2026-12-22).
fn retake(
    lost: &mut Vec<(u64, u64)>,
    heap_start: usize,
    cards_own: &[(usize, usize)],
    index: usize,
    scratch: &mut Vec<u8>,
    writes: &mut Vec<ShardedSmallWrite>,
    read: &mut dyn FnMut(usize, *mut u8, usize),
) {
    join(lost);
    while let Some((at, len)) = lost.pop() {
        let room = RETAKE_MOST.saturating_sub(scratch.len()) as u64;
        if room == 0 {
            lost.push((at, len));
            break;
        }
        let now = len.min(room);
        if now < len {
            lost.push((at + now, len - now));
        }
        let start = heap_start + at as usize;
        for (mut from, to) in outside(start, start + now as usize, cards_own) {
            while from < to {
                let len = (to - from).min(SMALL_MAX);
                // Numbered before its bytes are read, as a shard's are.
                let seq = next_seq();
                let scratch_off = scratch.len();
                scratch.resize(scratch_off + len, 0);
                // SAFETY: `scratch` is cached memory of `scratch_off + len` bytes.
                read(from, unsafe { scratch.as_mut_ptr().add(scratch_off) }, len);
                writes.push(ShardedSmallWrite {
                    at: (from - heap_start) as u64,
                    seq,
                    scratch_off: scratch_off as u32,
                    len: len as u16,
                    shard: index as u8,
                });
                from += len;
            }
        }
    }
}

/// Writers of a shard still taking bytes, by the parity of their generation
/// ([`WRITING`] per shard, a cache line each: one shared pair took two
/// contended atomic operations a range from every title thread).
#[repr(align(128))]
struct ShardWriting([std::sync::atomic::AtomicUsize; 2]);

static SHARD_WRITING: [ShardWriting; MAX_SHARDS] =
    [const { ShardWriting([const { std::sync::atomic::AtomicUsize::new(0) }; 2]) }; MAX_SHARDS];
const MAX_SHARDS: usize = 32;

/// Whether [`CARDS_OWN`] holds any range: when not (the usual case), an
/// announcement does not take its lock (a read lock and an `Arc` clone a
/// range, four contended atomic operations, xperf 12/07).
static CARDS_OWN_ANY: AtomicBool = AtomicBool::new(false);

type Shards = [Mutex<Shard>; SHARDS_MADE];

fn shards() -> &'static Shards {
    const { assert!(SHARDS_MADE > 0 && SHARDS_MADE <= MAX_SHARDS) };
    static SHARDS: OnceLock<Shards> = OnceLock::new();
    SHARDS.get_or_init(|| {
        tracing::info!(shards = SHARDS_MADE, "the fed graphics heap: announcements through shards of their own");
        std::array::from_fn(|_| Mutex::new(Shard::new()))
    })
}

/// This thread's shard, and its index.
fn my_shard(shards: &'static Shards) -> (usize, &'static Mutex<Shard>) {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    thread_local! {
        static MINE: std::cell::Cell<usize> = const { std::cell::Cell::new(usize::MAX) };
    }
    let i = MINE.with(|m| {
        if m.get() == usize::MAX {
            m.set(NEXT.fetch_add(1, Ordering::Relaxed));
        }
        m.get()
    });
    let i = i % shards.len();
    (i, &shards[i])
}

/// The card's own ranges as last told ([`cards_own`]), read without the feed's lock.
static CARDS_OWN: std::sync::RwLock<Option<Arc<Vec<(usize, usize)>>>> = std::sync::RwLock::new(None);

/// Moved each time [`CARDS_OWN`] changes (after it is written): an
/// announcement keeps the ranges per thread ([`cards_own_mine`]) and reads
/// only this, written once a change, where the read lock and the `Arc`
/// clone and drop were contended atomic operations at every announcement
/// (a fifth of a core at a heavy spot, xperf 12/07 cmac-r4-720p).
static CARDS_OWN_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// `f` given [`CARDS_OWN`] as this thread last took it, refreshed when
/// [`CARDS_OWN_GEN`] has moved (not cloned: its count is shared too).
fn cards_own_mine<R>(f: impl FnOnce(Option<&[(usize, usize)]>) -> R) -> R {
    thread_local! {
        static MINE: std::cell::RefCell<(u64, Option<Arc<Vec<(usize, usize)>>>)> = const { std::cell::RefCell::new((0, None)) };
    }
    let generation = CARDS_OWN_GEN.load(Ordering::Acquire);
    MINE.with(|m| {
        let mut m = m.borrow_mut();
        if m.0 != generation {
            // Taken after the generation was read: no older than it (a newer
            // one is taken again at the next announcement).
            m.1 = CARDS_OWN.read().unwrap_or_else(|e| e.into_inner()).clone();
            m.0 = generation;
        }
        f(m.1.as_deref().map(Vec::as_slice))
    })
}

/// Whether announcements go through the shards: with [`outside_lock`], and
/// not under the check (`CMAC_HEAP_CHECK=1`, diagnostics builds), whose model
/// is the feed's and filled under its lock. (Ours: one place for the two
/// conditions, which the feed's small writes ask too, [`Feed::queue`],
/// 2026-12-10.)
fn sharded() -> bool {
    #[cfg(feature = "diagnostics")]
    if check_on() {
        return false;
    }
    outside_lock()
}

/// What came of one try to put a range on the card ([`put_outside`]).
enum Put<W> {
    Done,
    /// Upload memory has to be made first, and nothing was taken.
    Want(W),
    /// The card's own ranges are others now, and nothing was taken.
    OwnMoved,
}

/// Puts `[at, to)` on the card but for the card's own ranges, and returns how many bytes
/// those held. `first`: the first range of `[at, to)` outside them and the
/// [`CARDS_OWN_GEN`] it was worked out at; `put`: one try at all of it. Asked anew before
/// each try, since the ranges may have moved while upload memory was made (`make`, no
/// lock held) or a lock was waited for.
fn put_outside<W, M>(
    (mut at, to): (usize, usize),
    mut first: impl FnMut(usize, usize) -> (u64, Option<(usize, usize)>),
    mut put: impl FnMut((usize, usize), u64, &mut Option<M>) -> Put<W>,
    mut make: impl FnMut(W) -> Option<M>,
) -> usize {
    let (mut made, mut refused) = (None, 0);
    while at < to {
        let (own, piece) = first(at, to);
        let Some((a, b)) = piece else {
            return refused + to - at;
        };
        match put((a, b), own, &mut made) {
            Put::Done => {
                refused += a - at;
                at = b;
            }
            Put::OwnMoved => {}
            Put::Want(want) => {
                drop(made.take());
                made = make(want);
                if made.is_none() {
                    owe(a, to);
                    return refused;
                }
            }
        }
    }
    refused
}

/// `CMAC_HEAP_DIRECT`: the announced `range` but for the card's own ranges,
/// whose bytes in it are returned. Each range between those goes into the card
/// buffer in place, or as one copy through this thread's shard where a stripe
/// of it may not be written now ([`direct`]). The stripes' locks are never held
/// while upload memory is made, nor while a large copy's bytes are taken:
/// those may be newer than its number says, never older.
///
/// The card's own ranges are looked at again where the range is decided, in the writers'
/// epoch or under the shard's lock. A writer that still finds them as they were is ahead
/// of the cut or the take of every submission made since they moved, so its bytes land
/// before what the card writes there.
fn written_in_place(
    shard: &Mutex<Shard>,
    index: usize,
    start: usize,
    range: (usize, usize),
    event: Event,
    limit: usize,
) -> usize {
    let first = |at: usize, to: usize| {
        let own = CARDS_OWN_GEN.load(Ordering::Acquire);
        (own, own_split(at, to).map_or(Some((at, to)), |split| split.first().copied()))
    };
    let put = |(a, b): (usize, usize), own: u64, made: &mut Option<Made>| {
        let len = b - a;
        let moved = || CARDS_OWN_GEN.load(Ordering::Acquire) != own;
        // (`CMAC_HEAP_SAME`, 2026-12-25: a wide one, but for what the card holds.)
        let range = (a - start, b - start);
        if let Some(looked) = direct::look(range) {
            let mut staged = None;
            let put = direct::place_changed(
                index,
                range,
                &looked,
                Put::Done,
                |same, runs, map| {
                    if moved() {
                        return Put::OwnMoved;
                    }
                    same.write(start, map, runs);
                    Put::Done
                },
                |same, runs, mark| {
                    let mut s = shard.lock().unwrap_or_else(|e| e.into_inner());
                    if moved() {
                        return Put::OwnMoved;
                    }
                    match s.stage_runs(index, same, runs, event, made) {
                        Ok(pending) => staged = Some(pending),
                        Err(want) => return Put::Want(want),
                    }
                    mark(GENERATION.load(Ordering::Relaxed));
                    publish_queued();
                    Put::Done
                },
            );
            if let Some(staged) = staged {
                staged.take();
            }
            return put;
        }
        let mut staged = None;
        let put = direct::place(
            index,
            (a - start, b - start),
            |dst| {
                if moved() {
                    return Put::OwnMoved;
                }
                take(a, dst, len);
                Put::Done
            },
            |marks| {
                let mut s = shard.lock().unwrap_or_else(|e| e.into_inner());
                if moved() {
                    return Put::OwnMoved;
                }
                if len > limit || !s.snapshot(index, start, a, len, event) {
                    match s.stage(index, start, a, len, event, made) {
                        Ok(pending) => staged = Some(pending),
                        Err(want) => return Put::Want(want),
                    }
                }
                // Moved only with every shard held: the take that gets this copy.
                let generation = GENERATION.load(Ordering::Relaxed);
                for mark in marks {
                    mark.queued(generation);
                }
                publish_queued();
                Put::Done
            },
            |put| matches!(put, Put::Done),
        );
        if let Some(staged) = staged {
            staged.take();
        }
        put
    };
    put_outside(range, first, put, Want::make)
}

/// `[from, to)` without the card's own ranges as they are now, where it holds
/// any of them. The usual case, none met: nothing is cut or allocated.
fn own_split(from: usize, to: usize) -> Option<OutsidePieces> {
    if !CARDS_OWN_ANY.load(Ordering::Acquire) {
        return None;
    }
    cards_own_mine(|own| Some(outside(from, to, intersecting_tail(from, to, own?)?)))
}
/// [`written`] through this thread's shard, the heap made: false when the
/// shards are off (the caller goes the feed's way).
fn written_sharded(address: usize, end: usize, event: Event) -> bool {
    if !sharded() {
        return false;
    }
    let shards = shards();
    let (start, stop) = range();
    if stop == 0 {
        return false;
    }
    let (from, to) = (address.max(start), end.min(stop));
    if from >= to {
        return true;
    }
    let (index, shard) = my_shard(shards);
    let limit = if shard_coalesce_on() { scratch_limit(crate::host::scatter::on()) } else { 0 };
    // (`CMAC_AMD_HEAP_SAME` gone off: fed as without it, no stripes' locks, `amdsame::off`.)
    if direct::in_use() && !amdsame::off() {
        let refused = written_in_place(shard, index, start, (from, to), event, limit);
        if refused > 0 {
            count(REFUSED, 1);
            count(REFUSED + 1, refused as u64);
        }
        try_early(QUEUED_BYTES.load(Ordering::Relaxed), crate::host::heap_early);
        return true;
    }
    let split = own_split(from, to);
    let single = [(from, to)];
    let pieces = if let Some(split) = &split {
        let kept: usize = split.iter().map(|&(a, b)| b - a).sum();
        count(REFUSED, 1);
        count(REFUSED + 1, (to - from - kept) as u64);
        if split.is_empty() {
            return true;
        }
        split.as_slice()
    } else {
        &single
    };
    let mut held = shard.lock().unwrap_or_else(|e| e.into_inner());
    // A small write in one piece (most announcements) needs no upload memory and no list
    // of ranges still to copy.
    if split.is_none() && to - from <= limit && held.snapshot(index, start, from, to - from, event) {
        publish_queued();
        drop(held);
    } else {
        stage_pieces(held, index, start, pieces, event, limit);
    }
    try_early(QUEUED_BYTES.load(Ordering::Relaxed), crate::host::heap_early);
    true
}

/// Tells the next submission that a shard holds copies. Set under the shard's
/// lock: a submission clears it before it takes the shards' queues with their
/// locks, so one seen set here is not stale (and a line set already is not
/// written).
#[inline]
fn publish_queued() {
    if !QUEUED.load(Ordering::Relaxed) {
        QUEUED.store(true, Ordering::Release);
    }
}

/// The announcements [`written_sharded`] does not snapshot in one piece: large ones and
/// those cut by the card's own ranges. `first`, the shard's lock, is held through the
/// first cut and let go before any bytes are copied into upload memory or any is made.
fn stage_pieces(
    first: std::sync::MutexGuard<'static, Shard>,
    index: usize,
    start: usize,
    pieces: &[(usize, usize)],
    event: Event,
    limit: usize,
) {
    let mut first = Some(first);
    let mut made: Option<Made> = None;
    let mut pending: [Option<Pending>; 4] = [const { None }; 4];
    let mut i = 0;
    while i < pieces.len() {
        let mut want = None;
        let mut n = 0;
        {
            let mut s = first.take().unwrap_or_else(|| shards()[index].lock().unwrap_or_else(|e| e.into_inner()));
            while i < pieces.len() && n < pending.len() {
                let (a, b) = pieces[i];
                let byte_len = b - a;
                if byte_len <= limit && s.snapshot(index, start, a, byte_len, event) {
                    i += 1;
                    continue;
                }
                match s.stage(index, start, a, byte_len, event, &mut made) {
                    Ok(p) => {
                        pending[n] = Some(p);
                        n += 1;
                        i += 1;
                    }
                    Err(w) => {
                        want = Some(w);
                        break;
                    }
                }
            }
            publish_queued();
        }
        for p in pending.iter_mut().take(n) {
            if let Some(p) = p.take() {
                p.take();
            }
        }
        drop(made.take());
        if let Some(w) = want {
            match keep::make(w) {
                Some(m) => made = Some(m),
                None => {
                    for &(a, b) in &pieces[i..] {
                        owe(a, b);
                    }
                    return;
                }
            }
        }
    }
}

/// Every shard's queue, taken for submission `number`, the generation moved on with all
/// shards held; with the feed's queue (`feed_queued`, its staging told by the caller)
/// merged in, in [`SEQ`] order. Returns the generation taken.
fn take_all(number: u64, feed_queued: &mut Vec<Queued>, c: &mut Coalesce) -> usize {
    let shards = shards();
    if c.scratch_pool.len() < shards.len() {
        c.scratch_pool.resize_with(shards.len(), Vec::new);
    }
    c.writes.clear();
    let held = shards.each_ref().map(|m| m.lock().unwrap_or_else(|e| e.into_inner()));
    let generation = next_generation();
    let (mut large, mut small) = (0, 0);
    for s in &held {
        large += s.queued.len();
        small += s.pending_small.len();
    }
    feed_queued.reserve(large);
    c.writes.reserve(small);
    let writes = &mut c.writes;
    let scratch_pool = &mut c.scratch_pool;
    drain_in_seq(
        held,
        short_locks(),
        feed_queued,
        |index, s, into| {
            if !s.queued.is_empty() {
                let Shard { staging, queued, .. } = s;
                take_queued_pieces(queued, |x| (x.arena, x.pieces), |arena| staging.taken(arena, number));
                into.append(queued);
                // (A burst's size is not kept.)
                queued.shrink_to(4096);
            }
            if !s.pending_small.is_empty() {
                std::mem::swap(&mut s.scratch, &mut scratch_pool[index]);
                s.scratch.clear();
                writes.append(&mut s.pending_small);
            }
        },
        |q| q.seq,
    );
    generation
}

/// The queues behind `held` (locks taken all together before the call) drained
/// into `into` by `drain` (index, queue, `into`), each lock let go once its
/// queue is empty, or with `one_by_one` off once all are; then `into` put in
/// [`SEQ`] order: the order the copies were numbered in, whichever queue held
/// them, so a later copy of the same bytes lands later on the card.
///
/// Why a lock may go before the others are drained: all of them were held at
/// one moment, so whatever is queued behind one let go is numbered after every
/// copy taken here, and belongs to the next submission and its generation.
///
/// Each queue is in number order already (numbered and pushed under its own
/// lock), so one queue alone is not sorted; the numbers are unique, so an
/// unstable sort keeps no tie.
fn drain_in_seq<G: std::ops::DerefMut, T, const N: usize>(
    held: [G; N],
    one_by_one: bool,
    into: &mut Vec<T>,
    mut drain: impl FnMut(usize, &mut G::Target, &mut Vec<T>),
    seq: impl Fn(&T) -> u64,
) where
    G::Target: Sized,
{
    let mut sources = usize::from(!into.is_empty());
    let mut kept: [Option<G>; N] = [const { None }; N];
    for (index, mut guard) in held.into_iter().enumerate() {
        let before = into.len();
        drain(index, &mut guard, into);
        sources += usize::from(into.len() != before);
        if one_by_one {
            drop(guard);
        } else {
            kept[index] = Some(guard);
        }
    }
    drop(kept);
    if sources > 1 {
        into.sort_unstable_by_key(|x| seq(x));
    }
}

/// A range queued under the feed's lock whose bytes are taken with it let go: all title
/// threads announce ranges, and taking the bytes of each in one section of one lock made
/// them wait on one another.
struct Pending {
    src: usize,
    dst: *mut u8,
    len: usize,
    /// The writers' count (feed's or shard's, of its generation) it is counted in.
    writer: &'static std::sync::atomic::AtomicUsize,
}

impl Pending {
    /// The bytes as they are now into the piece cut for them; the writer
    /// counted for it let go.
    fn take(self) {
        if !fastcopy::share(self.src, self.dst, self.len, take) {
            take(self.src, self.dst, self.len);
        }
        WRITER_WAITERS.finish(self.writer, crate::fence::wake_address);
    }
}

/// The runs of one announcement whose bytes are still to be taken, as
/// [`Pending`] is for one range ([`Shard::stage_runs`]).
struct PendingRuns {
    /// What their blocks are marked with until the bytes are there.
    ticket: u64,
    runs: direct::Runs,
    dst: *mut u8,
    writer: &'static std::sync::atomic::AtomicUsize,
}

impl PendingRuns {
    fn take(self) {
        direct::take_changed(self.ticket, &self.runs, self.dst);
        WRITER_WAITERS.finish(self.writer, crate::fence::wake_address);
    }
}

/// Title memory at `src` for the gap between two small writes, or for a small
/// write that had no upload memory: bytes no announcement carries now. What is
/// known of the card's blocks there is let go first ([`direct::forget`]).
fn take_unannounced(heap_start: usize, src: usize, dst: *mut u8, len: usize) {
    direct::forget(src - heap_start, src - heap_start + len);
    take(src, dst, len);
}

/// The submissions blocked in [`writers_done`] on a writers' count (`WaitOnAddress`), past its spins and
/// yields: only they register here, so the last writer of a count wakes them at once instead of their
/// sleeping out 1 ms (often a whole timer tick of up to 15.6 ms where nothing raised Windows' timer
/// resolution).
struct WriterWaiters(std::sync::atomic::AtomicUsize);

static WRITER_WAITERS: WriterWaiters = WriterWaiters(std::sync::atomic::AtomicUsize::new(0));

impl WriterWaiters {
    /// A writer of `writing` done: the last one wakes the registered submissions.
    fn finish(&self, writing: &std::sync::atomic::AtomicUsize, wake: impl FnOnce(*const std::ffi::c_void)) {
        // Pairs with the registration and recheck in [`Self::wait`]: either the last writer sees a waiter, or
        // the waiter sees the finished copy before it sleeps.
        if writing.fetch_sub(1, Ordering::SeqCst) == 1 && self.0.load(Ordering::SeqCst) != 0 {
            wake(writing.as_ptr().cast());
        }
    }

    /// Blocks until `writing` is none, a millisecond at most at a time (the old sleep's length, so a wake
    /// that is missed costs no more than before; without address waits the helper sleeps that
    /// millisecond).
    fn wait(&self, writing: &std::sync::atomic::AtomicUsize) {
        self.0.fetch_add(1, Ordering::SeqCst);
        loop {
            let count = writing.load(Ordering::SeqCst);
            if count == 0 {
                break;
            }
            // SAFETY: both values are live, aligned and of the same width for the call.
            unsafe {
                crate::fence::wait_on_address(
                    writing.as_ptr().cast(),
                    std::ptr::from_ref(&count).cast(),
                    size_of::<usize>(),
                    1,
                );
            }
        }
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// `CMAC_FEED_WAIT_WAKE`: with `CMAC_FEED_WAIT_SLEEP`, [`writers_done`] blocks on the busy writers' count
/// until its last writer wakes it ([`WriterWaiters`]) instead of sleeping 1 ms at a time. Read once.
fn feed_wait_wake() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let value = std::env::var("CMAC_FEED_WAIT_WAKE").ok().map(|v| v.trim().to_ascii_lowercase());
        !matches!(value.as_deref(), Some("0" | "off" | "false" | "no"))
    })
}

/// Whether the bytes of an announcement are taken with the lock let go
/// (the feed's or a shard's): `CMAC_OPT_FEED_UNLOCKED`, on unless set off,
/// the switch #1309 names for the same path. Off, every announcement goes
/// through the feed and takes its bytes under the feed's one lock, so no
/// writer is ever counted and a submission never waits for one
/// ([`writers_done`]): the way back if that wait shows on some machine.
fn outside_lock() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var_os("CMAC_OPT_FEED_UNLOCKED").is_none() || cmac_core::switch::on("CMAC_OPT_FEED_UNLOCKED");
        if !on {
            tracing::info!("the fed graphics heap: bytes taken under the feed's lock (CMAC_OPT_FEED_UNLOCKED=0), no shards");
        }
        on
    })
}

/// The queue's generation: moved on, under the feed's lock, by each
/// submission that takes the queue. A writer counted in a generation
/// belongs to the copies of that queue.
static GENERATION: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// Writers still taking bytes, by the parity of their generation.
static WRITING: [std::sync::atomic::AtomicUsize; 2] =
    [const { std::sync::atomic::AtomicUsize::new(0) }; 2];

/// Called under the feed's lock by a submission taking the queue: the
/// generation moves on; returns the one taken, to wait for.
fn next_generation() -> usize {
    GENERATION.fetch_add(1, Ordering::Relaxed)
}

/// With the feed's lock let go: waits until every writer of `generation`
/// has taken its bytes (a memcpy each, under a microsecond to a few), so
/// that no copy goes to the card from upload memory still being written.
fn writers_done(generation: usize) {
    let generation = generation & 1;
    wait_for_writers(std::iter::once(&WRITING[generation]).chain(SHARD_WRITING.iter().map(|w| &w.0[generation])));
}

/// Waits until each of `writers`, which nobody enters any more but to leave at once, has
/// reached none.
fn wait_for_writers<'a>(writers: impl Iterator<Item = &'a std::sync::atomic::AtomicUsize> + Clone) {
    let mut spins = 0u32;
    // (In one order with a writer in place's entry and its look at the epoch,
    // `direct::Lane::enter`. A plain load on x86-64.)
    let busy = || writers.clone().any(|w| w.load(Ordering::SeqCst) != 0);
    let mut since = None;
    let sleeps = feed_wait_sleep();
    // 2026-12-17. Another port uses 320 like CMAC. Compare an earlier address wait
    // against that control under writer contention. The final writer still wakes all
    // waiters and we recheck all shards.
    static SHORT: OnceLock<bool> = OnceLock::new();
    let limit = if *SHORT.get_or_init(|| std::env::var("CMAC_FEED_SHORT_WAIT").as_deref() == Ok("1")) { 96 } else { 320 };
    while busy() {
        spins += 1;
        if spins < 64 {
            std::hint::spin_loop();
        } else if !sleeps || spins < limit {
            since.get_or_insert_with(std::time::Instant::now);
            std::thread::yield_now();
        } else {
            // `CMAC_FEED_WAIT_SLEEP`.
            since.get_or_insert_with(std::time::Instant::now);
            if feed_wait_wake() {
                if let Some(writing) = writers.clone().find(|w| w.load(Ordering::Acquire) != 0) {
                    WRITER_WAITERS.wait(writing);
                }
            } else {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }
    }
    if let Some(since) = since {
        let elapsed = since.elapsed();
        // The hitch line.
        crate::host::note_hitch_us(crate::host::HITCH_HEAPFEED, elapsed.as_micros() as u64);
        waited_long(elapsed);
    }
}

/// `CMAC_FEED_WAIT_SLEEP` (on; an off word such as `0` or `off`: yields only, as before): [`writers_done`]
/// sleeps 1 ms at a time past its spins and 256 yields.
fn feed_wait_sleep() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("CMAC_FEED_WAIT_SLEEP").is_none() || cmac_core::switch::on("CMAC_FEED_WAIT_SLEEP"))
}

/// A submission waits this long or more for title writers only when one of
/// them was held off its core part-way through its copy.
const LONG_WAIT: std::time::Duration = std::time::Duration::from_millis(2);

/// A wait in [`writers_done`] past its spins: said once when it reaches
/// [`LONG_WAIT`], with the switch that removes the wait.
fn waited_long(waited: std::time::Duration) {
    if waited < LONG_WAIT {
        return;
    }
    static SAID: std::sync::Once = std::sync::Once::new();
    SAID.call_once(|| {
        tracing::warn!(
            waited_ms = waited.as_secs_f64() * 1e3,
            "the fed graphics heap: a submission waited for title threads still copying (said once; \
             CMAC_OPT_FEED_UNLOCKED=0 takes the bytes under the lock instead, with no wait)"
        );
    });
}

/// No upload memory could be made for a range of the heap: it did not go
/// up (said once).
fn no_upload_memory() {
    static SAID: std::sync::Once = std::sync::Once::new();
    SAID.call_once(|| tracing::warn!("the fed graphics heap: no upload memory; a range did not go up (said once)"));
}

/// The fed heap `shadow` (`Shadow::fed`) is made: it is registered, and its
/// whole range goes up from title memory, under the feed's lock (an
/// announcement is then either before it, and inside it, or after it, and
/// queued). Its upload memory is made first with no lock held
/// ([`Feed`]); the lock is then taken again, and if another fill came first
/// what was made is dropped with the lock let go. False if no upload memory
/// could be had for it (the heap is then not fed), or if another fill came
/// first.
pub(crate) fn fill(shadow: &Arc<Shadow>) -> bool {
    let (start, len) = shadow.span();
    let (start, end) = (start as usize, (start + len) as usize);
    let mut made: Option<Made> = None;
    // (`CMAC_REBAR_FED_HEAP`, 2026-12-22.)
    let map = direct::map(&shadow.buffer);
    loop {
        let mut feed = feed();
        if feed.heap.is_some() {
            drop(feed);
            drop(made);
            return false;
        }
        #[cfg(feature = "diagnostics")]
        if check_on() {
            feed.model = Some(vec![0; end - start]);
        }
        // Straight into the card's memory where the CPU maps it: no upload memory of the
        // heap's size.
        let filled = map.is_some_and(|map| direct::fill(map, start, end - start));
        if !filled && let Err(want) = feed.queue(start, start, end, &mut made, None) {
            #[cfg(feature = "diagnostics")]
            {
                feed.model = None;
            }
            drop(feed);
            drop(made.take());
            match want.make() {
                Some(m) => {
                    made = Some(m);
                    continue;
                }
                None => {
                    no_upload_memory();
                    return false;
                }
            }
        }
        #[cfg(feature = "diagnostics")]
        if check_on() {
            tracing::debug!(
                "the fed graphics heap's check (CMAC_HEAP_CHECK=1): title memory against what went up, at each flip and at \
                 each list's submission over the ranges its binds read"
            );
        }
        feed.heap = Some(Heap { start, end, shadow: shadow.clone() });
        // (`CMAC_HEAP_DIRECT`: before the range as well, for good.)
        match map {
            Some(map) => direct::start(map, start, end - start, filled),
            None => direct::start_queued(start, end - start),
        }
        // (Before the range: a caller that finds the range finds the copy.)
        let _ = FED.set(shadow.clone());
        RANGE[0].store(start as u64, Ordering::Release);
        RANGE[1].store(end as u64, Ordering::Release);
        drop(feed);
        drop(made);
        tracing::info!(
            "the title's graphics heap {start:#x}+{len:#x}: one buffer in the card's memory, fed from title memory at the \
             title's announcements {}; {}, nothing fetched back, no guards",
            if direct::in_place() { "straight where no list on the card reads, else through the copy queue" } else { "through the copy queue" },
            if amdsame::on() { "the 1 KiB blocks the card holds already left out (CMAC_AMD_HEAP_SAME)" } else { "nothing compared" }
        );
        return true;
    }
}

/// The fed heap, if it holds title memory `[start, start + len)`: another
/// title buffer inside the heap's shares its copy. Lock-free via [`FED`] and
/// [`RANGE`] (set once in [`fill`] before [`RANGE`] is published).
pub(crate) fn holding(start: u64, len: u64) -> Option<Arc<Shadow>> {
    holds(start, len).then(|| FED.get().cloned()).flatten()
}

/// The fed heap's title range (start, end), once its card buffer is made.
#[inline]
pub(crate) fn fed_range() -> Option<(u64, u64)> {
    let end = RANGE[1].load(Ordering::Acquire);
    (end != 0).then(|| (RANGE[0].load(Ordering::Acquire), end))
}

/// Whether title memory `[at, at + len)` lies in the fed heap (two loads).
pub(crate) fn holds(at: u64, len: u64) -> bool {
    let end = RANGE[1].load(Ordering::Acquire);
    end != 0 && at >= RANGE[0].load(Ordering::Acquire) && at.saturating_add(len) <= end
}

/// Whether title memory `[at, at + len)` meets a range the card alone writes ([`cards_own`]):
/// title memory does not hold those bytes, the card buffer does.
pub(crate) fn touches_cards_own(at: u64, len: u64) -> bool {
    if !CARDS_OWN_ANY.load(Ordering::Acquire) {
        return false;
    }
    let (from, to) = (at as usize, at.saturating_add(len) as usize);
    cards_own_mine(|own| own.is_some_and(|own| meets_sorted(own, from, to)))
}

/// Whether `[from, to)` meets one of the sorted, disjoint ranges `own`.
fn meets_sorted(own: &[(usize, usize)], from: usize, to: usize) -> bool {
    own.get(own.partition_point(|&(_, b)| b <= from)).is_some_and(|&(a, _)| a < to)
}

#[test]
fn a_range_meets_the_cards_own_only_where_they_share_bytes() {
    let own = [(0x1000, 0x2000), (0x3000, 0x4000)];
    assert!(!meets_sorted(&own, 0, 0x1000) && !meets_sorted(&own, 0x2000, 0x3000) && !meets_sorted(&own, 0x4000, 0x5000));
    assert!(meets_sorted(&own, 0xFFF, 0x1001) && meets_sorted(&own, 0x3FFF, 0x5000) && meets_sorted(&own, 0x3100, 0x3110));
    assert!(!meets_sorted(&[], 0, usize::MAX));
}

/// The fed heap's copy once its card buffer is made, with no lock: it is
/// made once and never let go (the feed holds it for the run), so what
/// is made on its buffer or answers with it needs no count of its own.
static FED: OnceLock<Arc<Shadow>> = OnceLock::new();

/// [`FED`], if title memory `[at, at + len)` lies in the fed heap.
pub(crate) fn copy_holding(at: u64, len: u64) -> Option<&'static Arc<Shadow>> {
    if !holds(at, len) {
        return None;
    }
    FED.get()
}

/// The card buffer, with the title range it is of (start, bytes), once it
/// is made. Lock-free: `fill` initializes [`FED`] and `RANGE[0]` before
/// releasing `RANGE[1]`.
pub(crate) fn card_buffer() -> Option<(ID3D12Resource, u64, u64)> {
    let end = RANGE[1].load(Ordering::Acquire);
    if end == 0 {
        return None;
    }
    let start = RANGE[0].load(Ordering::Acquire);
    let fed = FED.get()?;
    Some((fed.buffer.clone(), start, end - start))
}

const OUTSIDE_INLINE: usize = 4;

/// Stack-first storage for the disjoint pieces returned by [`outside`]. `cards_own` holds
/// only frame heaps 4 and 5 (typically 2–4 ranges), so announcements never heap-allocate
/// under `FEED`.
type OutsidePieces = smallvec::SmallVec<[(usize, usize); OUTSIDE_INLINE]>;
/// `[from, to)` without the ranges in `skip` (sorted and apart), in order.
fn outside(from: usize, to: usize, skip: &[(usize, usize)]) -> OutsidePieces {
    let mut out = OutsidePieces::new();
    if from >= to {
        return out;
    }
    if skip.is_empty() || to <= skip[0].0 || from >= skip[skip.len() - 1].1 {
        out.push((from, to));
        return out;
    }
    let mut at = from;
    for &(a, b) in skip {
        if b <= at {
            continue;
        }
        if a >= to {
            break;
        }
        if a > at {
            out.push((at, a));
        }
        at = at.max(b);
        if at >= to {
            break;
        }
    }
    if at < to {
        out.push((at, to));
    }
    out
}

/// These bytes of title memory, `[address, address + len)`, are final now
/// (`event`: what the title's announcement was). Cut to the heap's range:
/// their copy into the card buffer is queued, with the bytes as they are
/// now, ahead of the next host submission; what lies in the card's own
/// ranges ([`cards_own`]) is refused (counted). Before the card buffer is
/// made they are dropped (counted): its first fill carries them. Called
/// from any title thread.
///
/// Where a range needs upload memory not yet made, the feed's lock is let
/// go while it is made ([`Feed`]) and the announcement goes on from that
/// range with the lock taken again, the ranges worked out again with the
/// card's own ranges as they are then. Each range's bytes are taken and
/// its copy queued in one section of the lock, so a later copy of the same
/// bytes holds later bytes.
pub fn written(address: usize, len: usize, event: Event) {
    if len == 0 || !on() {
        return;
    }
    let end = address.saturating_add(len);
    // Outside the heap, once its range is known: no lock.
    let (start, stop) = range();
    // (`CMAC_AMD_HEAP_SAME` went off: the whole heap once more, on a title thread's own
    // announcement, which holds no lock of the layer's (a write of ours may come from inside a
    // submission: not there), so that a block left out before is repaired. One load otherwise.)
    if stop != 0 && event != Event::Layer && amdsame::resend_due() {
        tracing::info!("{}: the whole fed graphics heap sent once more", amdsame::SWITCH);
        written(start, stop - start, Event::Layer);
    }
    if stop != 0 && (address >= stop || end <= start) {
        return;
    }
    // `CMAC_SAME_COUNT` (a measurement, `crate::sameness`): what of the
    // range is as it was last announced. Nothing below changes with it; the
    // card's own ranges are not left out of its count (2026-12-18).
    if stop != 0 && crate::sameness::on() {
        crate::sameness::heap(start, stop - start, address.max(start), end.min(stop), event as usize);
    }
    if written_sharded(address, end, event) {
        return;
    }
    // Where the bytes not yet queued begin, and upload memory made for the
    // range there.
    let mut at = address;
    let mut made: Option<Made> = None;
    // Whether this announcement is counted among those refused in part.
    let mut refused = false;
    // Ranges queued whose bytes are taken with the lock let go.
    let mut pending: Vec<Pending> = Vec::new();
    loop {
        let mut feed = feed();
        let held = std::time::Instant::now();
        // The heap was made while this thread waited for the lock: other threads announce
        // through their shards now, and so does this one.
        if stop == 0 && at == address && range().1 != 0 && sharded() {
            drop(feed);
            return written(address, len, event);
        }
        let Some(heap) = &feed.heap else {
            drop(feed);
            drop(made);
            count(DROPPED, 1);
            count(DROPPED + 1, len as u64);
            return;
        };
        let (start, from, to) = (heap.start, at.max(heap.start), end.min(heap.end));
        // The range that wants upload memory, and where it begins.
        let mut wanted: Option<(Want, usize)> = None;
        if from < to {
            let pieces = outside(from, to, &feed.cards_own);
            let mut kept = 0;
            for (a, b) in pieces {
                match feed.queue(start, a, b, &mut made, Some(&mut pending)) {
                    Ok(()) => {
                        kept += b - a;
                        count(2 * event as usize, 1);
                        count(2 * event as usize + 1, (b - a) as u64);
                        // With the check: the differing runs this covers are stated.
                        #[cfg(feature = "diagnostics")]
                        if let Feed { follow, model: Some(model), .. } = &mut *feed {
                            follow.stated(a, b, event, model, start);
                        }
                    }
                    Err(want) => {
                        wanted = Some((want, a));
                        break;
                    }
                }
            }
            // The card's own bytes passed over in this section.
            let passed = wanted.as_ref().map_or(to, |w| w.1) - from;
            if kept < passed {
                if !refused {
                    count(REFUSED, 1);
                    refused = true;
                }
                count(REFUSED + 1, (passed - kept) as u64);
            }
        }
        drop(feed);
        count(HELD_US, held.elapsed().as_micros() as u64);
        for p in pending.drain(..) {
            p.take();
        }
        // Made for a range that came out otherwise: dropped unlocked.
        drop(made.take());
        let Some((want, a)) = wanted else {
            try_early(QUEUED_BYTES.load(Ordering::Relaxed), crate::host::heap_early);
            return;
        };
        match keep::make(want) {
            Some(m) => made = Some(m),
            None => {
                owe(a, end);
                return;
            }
        }
        at = a;
    }
}

/// The fed heap's `(start, end)`; `end` is 0 until the heap is known. `end` is
/// read first: `fill` releases `RANGE[0]` before `RANGE[1]`, so a nonzero end
/// means its start is in place. Read the other way round, a first publish could
/// pair a start of 0 with a real end and send a title address as an offset.
fn range() -> (usize, usize) {
    let end = RANGE[1].load(Ordering::Acquire) as usize;
    let start = RANGE[0].load(Ordering::Acquire) as usize;
    (start, end)
}

/// The layer itself wrote title memory `[at, at + len)` on the CPU (a value
/// a title list writes when it has run, what a card wrote put back, a title
/// copy carried out in memory: `crate::watch::our_write`,
/// `crate::queue::Written`): what of it lies in the fed heap goes up to the
/// card buffer as an announcement does, since title memory is the truth of
/// every byte the CPU writes there.
pub(crate) fn layer_wrote(at: usize, len: usize) {
    let (start, end) = range();
    if end != 0 && at < end && at.saturating_add(len) > start {
        written(at, len, Event::Layer);
    }
}

/// `ranges` sorted and joined in place, the empty ones left out; nothing allocated for
/// the usual few.
fn canonical_card_ranges(ranges: &[(usize, usize)]) -> OutsidePieces {
    let mut joined: OutsidePieces = ranges.iter().copied().filter(|&(a, b)| a < b).collect();
    joined.sort_unstable();
    joined.dedup_by(|next, prev| {
        let joins = next.0 <= prev.1;
        if joins {
            prev.1 = prev.1.max(next.1);
        }
        joins
    });
    joined
}

/// The set of title address ranges `[from, to)` the card alone writes (the
/// title's frame heaps 4 and 5) is now `ranges`: what an announcement holds
/// there is refused ([`written`]). The hooks tell it at each frame flip.
pub fn cards_own(ranges: &[(usize, usize)]) {
    let joined = canonical_card_ranges(ranges);
    {
        // 2026-12-20.
        let shared = CARDS_OWN.read().unwrap_or_else(|e| e.into_inner());
        if shared.as_deref().map(Vec::as_slice) == Some(joined.as_slice()) {
            return;
        }
    }
    {
        let mut shared = CARDS_OWN.write().unwrap_or_else(|e| e.into_inner());
        // Kept when the same, so the threads' copies stay good.
        if shared.as_deref().map(Vec::as_slice) == Some(joined.as_slice()) {
            return;
        }
        let before = shared.replace(Arc::new(joined.to_vec()));
        CARDS_OWN_GEN.fetch_add(1, Ordering::Release);
        // (`CMAC_HEAP_SAME`: the card wrote what it owned until now, and writes what it owns
        // from now on, 2026-12-25.)
        let (start, end) = range();
        for &(from, to) in before.iter().flat_map(|before| before.iter()).chain(&joined) {
            let (from, to) = (from.max(start), to.min(end));
            if from < to {
                direct::forget(from - start, to - start);
            }
        }
    }
    CARDS_OWN_ANY.store(!joined.is_empty(), Ordering::Release);
    feed().cards_own = joined.into_vec();
}

/// The heap's named parts are now `named` (the title's frame heaps' buffers
/// and pools, as the hooks know them): the check reports the bytes that
/// differ by them. The hooks tell it at each frame flip.
pub fn regions(named: &[Region]) {
    #[cfg(feature = "diagnostics")]
    if check_on() {
        let mut feed = feed();
        if feed.regions.len() != named.len() || feed.regions.iter().zip(named).any(|(a, b)| (a.from, a.to) != (b.from, b.to)) {
            feed.regions = named.to_vec();
        }
    }
    #[cfg(not(feature = "diagnostics"))]
    let _ = named;
}

/// The title's frame heaps flipped (after the flip's own [`written`]
/// calls): with the check, title memory is compared with what went up, the
/// flip is counted ([`FLIPS`]), and the differing ranges of lists' reads
/// that are followed far enough are settled ([`Follow::flipped`]).
pub fn flipped() {
    #[cfg(feature = "diagnostics")]
    crate::passrec::flip();
    #[cfg(feature = "diagnostics")]
    if check_on() && on() {
        check();
        let flips = FLIPS.fetch_add(1, Ordering::Relaxed) + 1;
        let lines = feed().follow.flipped(flips);
        for line in lines {
            tracing::debug!("{line}");
        }
    }
}

/// The check's counts since the last report: flips checked, bytes that
/// differed, the 4 KiB pages they lay in, and of the bytes those in the
/// card's own ranges.
#[cfg(feature = "diagnostics")]
static CHECKED: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// At a flip, with the check: title memory over the heap's range but the
/// transient pool against the model, under the feed's lock (no announcement
/// changes either meanwhile). One line when something differs: the bytes,
/// the 4 KiB pages they lie in, those in the card's own ranges, and the
/// first sixteen differing bytes with what went up and what is there now.
#[cfg(feature = "diagnostics")]
fn check() {
    const CHUNK: usize = 1 << 20;
    let feed = feed();
    let (Some(heap), Some(model)) = (&feed.heap, &feed.model) else { return };
    let transient = (TRANSIENT[0].load(Ordering::Relaxed) as usize, TRANSIENT[1].load(Ordering::Relaxed) as usize);
    // Not before the transient pool is known: its pages would be compared.
    if transient.0 >= transient.1 {
        return;
    }
    let skip = [transient];
    // The bytes that differ, by named part; the last count is of those in
    // none.
    let mut by_part = vec![0u64; feed.regions.len() + 1];
    let own = |at: usize| {
        let i = feed.cards_own.partition_point(|&(_, b)| b <= at);
        feed.cards_own.get(i).is_some_and(|&(a, _)| a <= at)
    };
    let mut now = vec![0u8; CHUNK];
    let (mut bytes, mut pages, mut in_own, mut unread) = (0u64, 0u64, 0u64, 0u64);
    let mut last_page = usize::MAX;
    // The first differing bytes: the address, what went up, what title
    // memory holds.
    let mut first: Vec<(usize, u8, u8)> = Vec::new();
    for (a, b) in outside(heap.start, heap.end, &skip) {
        let mut at = a;
        while at < b {
            let n = (b - at).min(CHUNK);
            let now = &mut now[..n];
            if !crate::safecopy::copy_known(at as *const u8, now.as_mut_ptr(), n) && !crate::host::read_title(at as *const u8, now) {
                unread += n as u64;
                at += n;
                continue;
            }
            let was = &model[at - heap.start..at - heap.start + n];
            if now != was {
                for (i, (&is, &went)) in now.iter().zip(was).enumerate().filter(|(_, (x, y))| x != y) {
                    let address = at + i;
                    bytes += 1;
                    if address >> 12 != last_page {
                        last_page = address >> 12;
                        pages += 1;
                    }
                    in_own += u64::from(own(address));
                    let part = feed.regions.iter().position(|r| (r.from..r.to).contains(&address));
                    by_part[part.unwrap_or(feed.regions.len())] += 1;
                    if first.len() < 16 {
                        first.push((address, went, is));
                    }
                }
            }
            at += n;
        }
    }
    let parts: Vec<String> = by_part
        .iter()
        .enumerate()
        .filter(|(_, n)| **n > 0)
        .map(|(i, n)| format!("{} {n}", feed.regions.get(i).map_or("elsewhere in the heap", |r| r.name)))
        .collect();
    drop(feed);
    for (c, v) in CHECKED.iter().zip([1, bytes, pages, in_own]) {
        c.fetch_add(v, Ordering::Relaxed);
    }
    if bytes > 0 || unread > 0 {
        let first: Vec<String> = first.iter().map(|(a, went, is)| format!("{a:#x} {went:02x}>{is:02x}")).collect();
        tracing::debug!(
            "the fed graphics heap at the flip: {bytes} bytes of title memory differ from what went up, in {pages} pages \
             of 4 KiB, {in_own} of them in the card's own ranges; by part: {}; the first (address, the byte that went \
             up > the byte there now) {}; {unread} bytes could not be read",
            parts.join(", "),
            first.join(", ")
        );
    }
}

/// The frame heaps' flips since the check began ([`flipped`]): the clock
/// the check measures lists and announcements by. The title records the
/// lists of frame k between the flip that begins k and the next one, and
/// states frame k's frame-heap bytes final at its write-back job (after
/// the first flip) and at the next flip's ranges.
#[cfg(feature = "diagnostics")]
static FLIPS: AtomicU64 = AtomicU64::new(0);

/// A program whose bind asked for a range: its stage and the first 8 bytes
/// of its hash, as other lines print programs.
#[cfg(feature = "diagnostics")]
#[derive(Clone, Copy, PartialEq, Eq)]
struct Program {
    stage: &'static str,
    hash: u64,
}

#[cfg(feature = "diagnostics")]
fn program_words(program: Option<Program>) -> String {
    match program {
        Some(p) => format!("{} {:016x}", p.stage, p.hash),
        None => "no program (a bind outside a stage's roots and tables)".to_owned(),
    }
}

#[cfg(feature = "diagnostics")]
thread_local! {
    /// With the check: the program whose stage this thread binds
    /// ([`Binding`]).
    static PROGRAM: std::cell::Cell<Option<Program>> = const { std::cell::Cell::new(None) };
    /// With the check: the submission this thread prepares: its host
    /// queue ([`Submitting`], `usize::MAX` none), and whether its lists are
    /// a part a queue held behind a wait and released ([`Released`]).
    static SUBMITTING: std::cell::Cell<(usize, bool)> = const { std::cell::Cell::new((usize::MAX, false)) };
}

/// With the check, while a stage of a draw or dispatch is bound
/// (`crate::draw`, `State::bind`): the asks of the fed heap this thread
/// makes meanwhile are that stage's program's. Nothing without the check.
#[cfg(feature = "diagnostics")]
#[must_use]
pub(crate) struct Binding(Option<Option<Program>>);

#[cfg(feature = "diagnostics")]
impl Binding {
    /// The stage `stage` of the program whose hash is `hash` (as logged).
    pub(crate) fn stage(stage: &'static str, hash: &str) -> Binding {
        if !check_on() {
            return Binding(None);
        }
        let hash = hash.get(..16).and_then(|h| u64::from_str_radix(h, 16).ok()).unwrap_or(0);
        Binding(Some(PROGRAM.replace(Some(Program { stage, hash }))))
    }
}

#[cfg(feature = "diagnostics")]
impl Drop for Binding {
    fn drop(&mut self) {
        if let Some(before) = self.0.take() {
            PROGRAM.set(before);
        }
    }
}

/// With the check, while `Host::submit` prepares a submission on this
/// thread: the host queue its lists go to (`crate::queues`).
#[cfg(feature = "diagnostics")]
#[must_use]
pub(crate) struct Submitting(Option<usize>);

#[cfg(feature = "diagnostics")]
impl Submitting {
    pub(crate) fn to(queue: usize) -> Submitting {
        if !check_on() {
            return Submitting(None);
        }
        let (before, held) = SUBMITTING.get();
        SUBMITTING.set((queue, held));
        Submitting(Some(before))
    }
}

#[cfg(feature = "diagnostics")]
impl Drop for Submitting {
    fn drop(&mut self) {
        if let Some(before) = self.0.take() {
            SUBMITTING.set((before, SUBMITTING.get().1));
        }
    }
}

/// With the check, while a part a queue held behind a wait is submitted
/// (`crate::queue::release_held`): its lists are such a part.
#[cfg(feature = "diagnostics")]
#[must_use]
pub(crate) struct Released(Option<bool>);

#[cfg(feature = "diagnostics")]
impl Released {
    pub(crate) fn part() -> Released {
        if !check_on() {
            return Released(None);
        }
        let (queue, before) = SUBMITTING.get();
        SUBMITTING.set((queue, true));
        Released(Some(before))
    }
}

#[cfg(feature = "diagnostics")]
impl Drop for Released {
    fn drop(&mut self) {
        if let Some(before) = self.0.take() {
            SUBMITTING.set((SUBMITTING.get().0, before));
        }
    }
}

/// Who asked for a range: the bind's kind (`crate::askwhy`), and the
/// program whose bind it was.
#[cfg(feature = "diagnostics")]
type Asker = (&'static str, Option<Program>);

/// With the check: the ranges of the fed heap a list's binds read (each
/// ask of the fed heap's copy, `Shadow::refresh`), each once, compared with
/// the model at the list's submission ([`Reads::check`]). Left out: asks
/// that declare no size, asks of what the card writes (unordered views, a
/// copy's destination), asks spanning a whole copy, and asks of more than
/// [`reads::WIDEST`] bytes (a view of a pool, a frame heap or the heap
/// itself that its stage reads a part of by an index: most of it is other
/// lists' memory, some still being written), each counted. A range asked
/// for twice in a list is its first asker's.
#[cfg(feature = "diagnostics")]
#[derive(Default)]
pub(crate) struct Reads {
    /// The first address, the bytes, and who asked.
    ranges: Vec<(u64, u64, Asker)>,
    seen: std::collections::HashSet<(u64, u64)>,
    /// [`FLIPS`] when the first range was noted: the frame the list's
    /// binds were recorded in.
    recorded: u64,
}

/// The reads' counts since the last report: ranges compared and their
/// bytes; ranges that differed, their differing bytes, and of the ranges
/// those in the transient pool; asks left out for no size, for their kind;
/// ranges cut for the card's own memory; ranges that could not be read;
/// asks left out for their width.
#[cfg(feature = "diagnostics")]
static READS: [AtomicU64; 10] = [const { AtomicU64::new(0) }; 10];
#[cfg(feature = "diagnostics")]
mod reads {
    pub(super) const RANGES: usize = 0;
    pub(super) const BYTES: usize = 1;
    pub(super) const DIFFER: usize = 2;
    pub(super) const DIFFER_BYTES: usize = 3;
    pub(super) const DIFFER_TRANSIENT: usize = 4;
    pub(super) const NO_SIZE: usize = 5;
    pub(super) const KIND: usize = 6;
    pub(super) const OWN: usize = 7;
    pub(super) const UNREAD: usize = 8;
    pub(super) const WIDE: usize = 9;
    /// The bytes of the widest ask compared.
    pub(super) const WIDEST: u64 = 1 << 20;
    /// The differing ranges said in full between two reports, at most:
    /// this many for each part of the heap, none of them said before (the
    /// ranges of a run's start do not use up the world's).
    pub(super) const SAID_MOST: u32 = 8;
    /// And in a whole run, at most: each differing range is looked for
    /// among those said.
    pub(super) const SAID_IN_ALL: usize = 1024;
    /// The readers the report names, the most differing ranges first.
    pub(super) const READERS_SAID: usize = 16;
}

/// The list being submitted, for the check ([`Reads::check`]): its host
/// queue (`usize::MAX`: not known), whether it is a part a queue held and
/// released, its submission's number (`crate::host::started`), and
/// [`FLIPS`] when its binds were recorded.
#[cfg(feature = "diagnostics")]
#[derive(Clone, Copy)]
struct Sent {
    queue: usize,
    held: bool,
    number: u64,
    recorded: u64,
}

/// A reader of a differing range in the tally: who asked, the heap's part,
/// the host queue, whether the list was a released part, and whether it was
/// submitted after a flip that followed the recording of its binds.
#[cfg(feature = "diagnostics")]
type ReaderKey = (Asker, &'static str, usize, bool, bool);

/// The differing ranges and their differing bytes since the last report, by
/// reader.
#[cfg(feature = "diagnostics")]
static READS_BY: Mutex<Vec<(ReaderKey, (u64, u64))>> = Mutex::new(Vec::new());

/// The differing ranges said in full so far (their first address and
/// bytes), and how many of each part of the heap since the last report
/// ([`reads::SAID_MOST`]).
#[cfg(feature = "diagnostics")]
type Said = (Vec<(usize, usize)>, Vec<(&'static str, u32)>);
#[cfg(feature = "diagnostics")]
static READS_SAID: Mutex<Said> = Mutex::new((Vec::new(), Vec::new()));

/// Whether the differing range `[a, b)` in `part` is to be said in full:
/// not said before, and its part's count not full.
#[cfg(feature = "diagnostics")]
fn say(a: usize, b: usize, part: &'static str) -> bool {
    let mut said = READS_SAID.lock().unwrap_or_else(|e| e.into_inner());
    let (ranges, parts) = &mut *said;
    if ranges.len() >= reads::SAID_IN_ALL || ranges.contains(&(a, b - a)) {
        return false;
    }
    let at = match parts.iter().position(|(p, _)| *p == part) {
        Some(at) => at,
        None => {
            parts.push((part, 0));
            parts.len() - 1
        }
    };
    if parts[at].1 >= reads::SAID_MOST {
        return false;
    }
    parts[at].1 += 1;
    ranges.push((a, b - a));
    true
}

#[cfg(feature = "diagnostics")]
impl Reads {
    /// A bind asks for `len` bytes at title address `address` of the fed
    /// heap (cut to the heap's end), by `ask`, for the program this thread
    /// binds ([`Binding`]).
    pub(crate) fn note(&mut self, address: u64, len: u64, ask: crate::askwhy::Ask) {
        use crate::askwhy::Who;
        if matches!(ask.who(), Who::RootUav | Who::TableUav | Who::CopyDest | Who::HeapViews | Who::RtWhole) {
            READS[reads::KIND].fetch_add(1, Ordering::Relaxed);
            return;
        }
        let Some(declared) = ask.declared() else {
            READS[reads::NO_SIZE].fetch_add(1, Ordering::Relaxed);
            return;
        };
        let len = len.min(declared);
        if len > reads::WIDEST {
            READS[reads::WIDE].fetch_add(1, Ordering::Relaxed);
            return;
        }
        if len != 0 && self.seen.insert((address, len)) {
            if self.ranges.is_empty() {
                self.recorded = FLIPS.load(Ordering::Relaxed);
            }
            self.ranges.push((address, len, (ask.who_words(), PROGRAM.get())));
        }
    }

    /// At the list's submission, before the copies queued are sent: each
    /// range's bytes in title memory against the model, the submission
    /// as this thread prepares it ([`Submitting`], [`Released`]).
    pub(crate) fn check(&mut self) {
        if !self.ranges.is_empty() {
            let (queue, held) = SUBMITTING.get();
            compare(&self.ranges, Sent { queue, held, number: crate::host::started(), recorded: self.recorded });
        }
        self.ranges.clear();
        self.seen.clear();
    }

    /// At the list's reset.
    pub(crate) fn reuse(&mut self) {
        use crate::host::Reuse;
        self.ranges.reuse();
        self.seen.reuse();
    }
}

/// Differing bytes less than this far apart are one run.
#[cfg(feature = "diagnostics")]
const RUN_GAP: usize = 16;
/// The runs of a differing range said and followed, at most: its first.
#[cfg(feature = "diagnostics")]
const RUNS: usize = 8;
/// The bytes of title memory kept from a run's start at the submission,
/// against which an announcement's are held ([`Stated::same`]).
#[cfg(feature = "diagnostics")]
const SAMPLE: usize = 16;
/// The flips after a submission over which its differing ranges are
/// followed: as many as a frame heap has buffers at most, so a range of a
/// frame heap is not followed into its buffer's next frame.
#[cfg(feature = "diagnostics")]
const FOLLOW_FLIPS: u64 = 3;
/// The differing ranges followed at once, at most; more are counted.
#[cfg(feature = "diagnostics")]
const FOLLOW_MOST: usize = 4096;

/// An announcement ([`written`]) that covered the first byte of a run of
/// differing bytes after the list's submission.
#[cfg(feature = "diagnostics")]
#[derive(Clone, Copy)]
struct Stated {
    event: Event,
    /// Whether the list's flight had landed (`crate::host::finished`).
    landed: bool,
    /// Flips between the submission and the announcement.
    flips: u64,
    /// Whether the announcement carried, from the run's start, the bytes
    /// title memory held at the submission: the bytes the list was sent
    /// beside are the ones the title stated final then.
    same: bool,
}

/// A run of differing bytes of a followed range: title memory `[from, to)`,
/// the first [`SAMPLE`] bytes from `from` at the submission (`n` of them),
/// and the first announcement that covered `from`.
#[cfg(feature = "diagnostics")]
struct Run {
    from: usize,
    to: usize,
    now: [u8; SAMPLE],
    n: u8,
    stated: Option<Stated>,
}

/// A differing range of a list's reads, followed from the list's
/// submission until each of its runs is stated or [`FOLLOW_FLIPS`] flips
/// have passed.
#[cfg(feature = "diagnostics")]
struct Followed {
    /// Its number in the lines.
    id: u64,
    /// Whether the range was said in full: its outcome is said too.
    said: bool,
    /// Title memory `[at, at + len)`, in the heap's part `part`.
    at: usize,
    len: usize,
    part: &'static str,
    asker: Asker,
    sent: Sent,
    /// [`FLIPS`] at the submission.
    flip: u64,
    runs: Vec<Run>,
    /// The range's runs beyond those followed.
    more: u32,
}

#[cfg(feature = "diagnostics")]
impl Followed {
    /// The line said when a range said in full is settled.
    fn line(&self) -> String {
        let stated = self.runs.iter().filter(|r| r.stated.is_some()).count();
        let runs: Vec<String> = self
            .runs
            .iter()
            .map(|r| {
                let place = format!("+{:#x} ({} bytes)", r.from - self.at, r.to - r.from);
                match r.stated {
                    None => format!("{place}: not stated"),
                    Some(s) => format!(
                        "{place}: {} {} {} flips after the submission, {} bytes",
                        s.event.words(),
                        if s.landed { "after its flight landed," } else { "before its flight landed," },
                        s.flips,
                        if s.same { "the same" } else { "other" },
                    ),
                }
            })
            .collect();
        format!(
            "the fed graphics heap's range {} ({:#x} bytes at {:#x} in {}, read by a {} of {}, submission {}) followed to the \
             title's statements: {stated} of its first {} runs of differing bytes (of {}) stated by the flip {FOLLOW_FLIPS} \
             after the submission: {}",
            self.id,
            self.len,
            self.at,
            self.part,
            self.asker.0,
            program_words(self.asker.1),
            self.sent.number,
            self.runs.len(),
            self.runs.len() + self.more as usize,
            runs.join(", "),
        )
    }
}

/// The outcome of a settled range, by its first run: stated before the
/// list's flight landed (the same bytes, other bytes), after it landed and
/// before the next flip (same, other), by flip [`FOLLOW_FLIPS`] (same,
/// other), or not by then.
#[cfg(feature = "diagnostics")]
const OUTCOMES: usize = 7;

#[cfg(feature = "diagnostics")]
fn outcome(stated: Option<Stated>) -> usize {
    match stated {
        Some(s) if !s.landed => usize::from(!s.same),
        Some(s) if s.flips == 0 => 2 + usize::from(!s.same),
        Some(s) => 4 + usize::from(!s.same),
        None => 6,
    }
}

/// The ranges settled since the last report, by the heap's part, whether
/// the list was submitted after a flip that followed its recording, and
/// whether it was a released part ([`outcome`]); and the differing ranges
/// not followed ([`FOLLOW_MOST`]).
#[cfg(feature = "diagnostics")]
type OutcomeKey = (&'static str, bool, bool);
#[cfg(feature = "diagnostics")]
static SETTLED: Mutex<Vec<(OutcomeKey, [u64; OUTCOMES])>> = Mutex::new(Vec::new());
#[cfg(feature = "diagnostics")]
static UNFOLLOWED: AtomicU64 = AtomicU64::new(0);

/// The differing ranges being followed, under the feed's lock: a range is
/// added at its list's submission ([`compare`]), every announcement queued
/// marks the runs whose first byte it covers ([`Follow::stated`]), and at
/// each flip the ranges whose runs are all stated, or whose
/// [`FOLLOW_FLIPS`] flips have passed, are settled ([`Follow::flipped`]).
#[cfg(feature = "diagnostics")]
struct Follow {
    ranges: Vec<Followed>,
    /// Each followed run's first byte, its range's place in `ranges` and
    /// its place in that range's runs; sorted by the first byte when
    /// `sorted`.
    index: Vec<(usize, u32, u8)>,
    sorted: bool,
    next: u64,
}

#[cfg(feature = "diagnostics")]
impl Follow {
    const fn new() -> Follow {
        Follow { ranges: Vec::new(), index: Vec::new(), sorted: true, next: 0 }
    }

    /// A differing range `[at, at + now.len())` of a list's reads at its
    /// submission: `runs` its first runs of differing bytes (offsets from
    /// `at`), `more` the others, `now` title memory over it. Its number,
    /// unless [`FOLLOW_MOST`] are followed already.
    #[allow(clippy::too_many_arguments)]
    fn add(
        &mut self,
        at: usize,
        now: &[u8],
        part: &'static str,
        asker: Asker,
        sent: Sent,
        runs: &[(usize, usize)],
        more: u32,
        said: bool,
    ) -> Option<u64> {
        if self.ranges.len() >= FOLLOW_MOST {
            UNFOLLOWED.fetch_add(1, Ordering::Relaxed);
            return None;
        }
        let id = self.next;
        self.next += 1;
        let place = self.ranges.len() as u32;
        let index = &mut self.index;
        let runs = runs
            .iter()
            .enumerate()
            .map(|(k, &(from, to))| {
                let n = SAMPLE.min(now.len() - from);
                let mut sample = [0; SAMPLE];
                sample[..n].copy_from_slice(&now[from..from + n]);
                index.push((at + from, place, k as u8));
                Run { from: at + from, to: at + to, now: sample, n: n as u8, stated: None }
            })
            .collect();
        self.sorted = false;
        self.ranges.push(Followed {
            id,
            said,
            at,
            len: now.len(),
            part,
            asker,
            sent,
            flip: FLIPS.load(Ordering::Relaxed),
            runs,
            more,
        });
        Some(id)
    }

    /// An announcement `event` of `[from, to)` was queued, its bytes now in
    /// `model` (the heap's from `start`): each followed run whose first
    /// byte it covers and that nothing stated yet is stated by it.
    fn stated(&mut self, from: usize, to: usize, event: Event, model: &[u8], start: usize) {
        if self.index.is_empty() {
            return;
        }
        if !self.sorted {
            self.index.sort_unstable_by_key(|r| r.0);
            self.sorted = true;
        }
        let Follow { ranges, index, .. } = self;
        let (flips, finished) = (FLIPS.load(Ordering::Relaxed), crate::host::finished());
        let first = index.partition_point(|r| r.0 < from);
        for &(at, place, k) in index[first..].iter().take_while(|r| r.0 < to) {
            let range = &mut ranges[place as usize];
            let run = &mut range.runs[usize::from(k)];
            if run.stated.is_some() {
                continue;
            }
            let n = usize::from(run.n).min(to - at);
            run.stated = Some(Stated {
                event,
                landed: finished >= range.sent.number,
                flips: flips.saturating_sub(range.flip),
                same: model[at - start..at - start + n] == run.now[..n],
            });
        }
    }

    /// Flip `now` ([`FLIPS`]): the ranges whose runs are all stated, or
    /// whose [`FOLLOW_FLIPS`] flips have passed, are settled and counted;
    /// the lines of those said in full come back.
    fn flipped(&mut self, now: u64) -> Vec<String> {
        let mut lines = Vec::new();
        let before = self.ranges.len();
        let mut settled = SETTLED.lock().unwrap_or_else(|e| e.into_inner());
        self.ranges.retain(|r| {
            if now < r.flip + FOLLOW_FLIPS && r.runs.iter().any(|run| run.stated.is_none()) {
                return true;
            }
            let key = (r.part, r.flip > r.sent.recorded, r.sent.held);
            let at = match settled.iter().position(|(k, _)| *k == key) {
                Some(at) => at,
                None => {
                    settled.push((key, [0; OUTCOMES]));
                    settled.len() - 1
                }
            };
            settled[at].1[outcome(r.runs.first().and_then(|run| run.stated))] += 1;
            if r.said {
                lines.push(r.line());
            }
            false
        });
        if self.ranges.len() != before {
            self.index.clear();
            for (place, r) in self.ranges.iter().enumerate() {
                for (k, run) in r.runs.iter().enumerate() {
                    self.index.push((run.from, place as u32, k as u8));
                }
            }
            self.sorted = false;
        }
        lines
    }
}

/// The ranges a list being submitted reads in the fed heap (the first
/// address, the bytes, who asked), outside the card's own: title memory now
/// against the model, under the feed's lock (every announcement so far is
/// in the model, and its copy goes ahead of the submission). A range that
/// differs is counted by its reader ([`ReaderKey`]), followed ([`Follow`]),
/// and the first [`reads::SAID_MOST`] apart ones of each part since the
/// last report are said with
/// the list's submission, the runs of differing bytes, and sixteen bytes of
/// both from the first that differs.
#[cfg(feature = "diagnostics")]
fn compare(ranges: &[(u64, u64, Asker)], sent: Sent) {
    let add = |at: usize, n: u64| {
        READS[at].fetch_add(n, Ordering::Relaxed);
    };
    let mut feed = feed();
    let Feed { heap, model, follow, cards_own, regions, .. } = &mut *feed;
    let (Some(heap), Some(model)) = (heap.as_ref(), model.as_ref()) else { return };
    let transient = (TRANSIENT[0].load(Ordering::Relaxed) as usize, TRANSIENT[1].load(Ordering::Relaxed) as usize);
    let late = FLIPS.load(Ordering::Relaxed).saturating_sub(sent.recorded);
    let mut now: Vec<u8> = Vec::new();
    for &(address, len, asker) in ranges {
        let (from, to) = ((address as usize).max(heap.start), (address.saturating_add(len) as usize).min(heap.end));
        if from >= to {
            continue;
        }
        let pieces = outside(from, to, cards_own.as_slice());
        if pieces.iter().map(|&(a, b)| b - a).sum::<usize>() < to - from {
            add(reads::OWN, 1);
        }
        for (a, b) in pieces {
            now.resize(b - a, 0);
            if !crate::safecopy::copy_known(a as *const u8, now.as_mut_ptr(), b - a) && !crate::host::read_title(a as *const u8, &mut now) {
                add(reads::UNREAD, 1);
                continue;
            }
            add(reads::RANGES, 1);
            add(reads::BYTES, (b - a) as u64);
            let went = &model[a - heap.start..b - heap.start];
            if now.as_slice() == went {
                continue;
            }
            // The differing bytes, and their runs (offsets from `a`): the
            // first [`RUNS`] kept, the others counted.
            let mut runs: Vec<(usize, usize)> = Vec::new();
            let (mut differing, mut more, mut end, mut kept) = (0u64, 0u32, None::<usize>, false);
            for (i, _) in now.iter().zip(went).enumerate().filter(|(_, (x, y))| x != y) {
                differing += 1;
                if end.is_some_and(|e| i < e + RUN_GAP) {
                    if kept && let Some(run) = runs.last_mut() {
                        run.1 = i + 1;
                    }
                } else {
                    kept = runs.len() < RUNS;
                    if kept {
                        runs.push((i, i + 1));
                    } else {
                        more += 1;
                    }
                }
                end = Some(i + 1);
            }
            let first = runs.first().map_or(0, |r| r.0);
            let in_transient = (transient.0..transient.1).contains(&a);
            let part = if in_transient {
                "the transient pool"
            } else {
                regions.iter().find(|r| (r.from..r.to).contains(&a)).map_or("elsewhere in the heap", |r| r.name)
            };
            add(reads::DIFFER, 1);
            add(reads::DIFFER_BYTES, differing);
            add(reads::DIFFER_TRANSIENT, u64::from(in_transient));
            {
                let key = (asker, part, sent.queue, sent.held, late > 0);
                let mut by = READS_BY.lock().unwrap_or_else(|e| e.into_inner());
                match by.iter_mut().find(|(k, _)| *k == key) {
                    Some((_, n)) => {
                        n.0 += 1;
                        n.1 += differing;
                    }
                    None => by.push((key, (1, differing))),
                }
            }
            let said = say(a, b, part);
            let id = follow.add(a, &now, part, asker, sent, &runs, more, said);
            if said {
                let hex = |bytes: &[u8]| bytes[first..bytes.len().min(first + 16)].iter().map(|b| format!("{b:02x}")).collect::<String>();
                let places: Vec<String> = runs.iter().map(|&(x, y)| format!("+{x:#x} ({} bytes)", y - x)).collect();
                tracing::warn!(
                    "the fed graphics heap at a list's submission (frame {}, submission {} to the {} queue{}, {late} flips after \
                     its binds were recorded): the {:#x} bytes at {a:#x} in {part} that a {} of {} reads differ from what \
                     went up in {differing} bytes, in {} runs (bytes under {RUN_GAP} apart are one run), the first {}; at \
                     +{first:#x}: went up {}, there now {}; the ask was {len:#x} bytes at {address:#x}; {}",
                    crate::frame::current(),
                    sent.number,
                    queue_words(sent.queue),
                    if sent.held { ", a part held behind a wait and released" } else { "" },
                    b - a,
                    asker.0,
                    program_words(asker.1),
                    runs.len() + more as usize,
                    places.join(", "),
                    hex(went),
                    hex(&now),
                    match id {
                        Some(id) => format!("followed as range {id}"),
                        None => format!("not followed ({FOLLOW_MOST} are)"),
                    },
                );
            }
        }
    }
}

/// A host queue's name for the check's lines.
#[cfg(feature = "diagnostics")]
fn queue_words(queue: usize) -> &'static str {
    if queue == usize::MAX { "unknown" } else { crate::queues::name(queue) }
}

/// The diagnostics report's lines of the check ([`CHECKED`], [`READS`],
/// [`SETTLED`]), per frame.
#[cfg(feature = "diagnostics")]
pub(crate) fn report(frames: f64) {
    if !check_on() {
        return;
    }
    let [flips, bytes, pages, own] = CHECKED.each_ref().map(|c| c.swap(0, Ordering::Relaxed) as f64 / frames);
    tracing::debug!(
        "the fed graphics heap's check per frame: {flips:.2} flips checked, {bytes:.0} bytes of title memory differing \
         from what went up, in {pages:.1} pages of 4 KiB, {own:.0} of the bytes in the card's own ranges"
    );
    let r = READS.each_ref().map(|c| c.swap(0, Ordering::Relaxed) as f64 / frames);
    let mut by = std::mem::take(&mut *READS_BY.lock().unwrap_or_else(|e| e.into_inner()));
    by.sort_unstable_by_key(|&(_, (ranges, _))| std::cmp::Reverse(ranges));
    let (named, rest) = by.split_at(by.len().min(reads::READERS_SAID));
    let mut readers: Vec<String> = named
        .iter()
        .map(|&(((who, program), part, queue, held, late), (ranges, bytes))| {
            format!(
                "a {who} of {} in {part}, {} queue{}{}: {ranges} ({bytes} bytes)",
                program_words(program),
                queue_words(queue),
                if held { ", released parts" } else { "" },
                if late { ", submitted after a flip since their recording" } else { "" },
            )
        })
        .collect();
    if !rest.is_empty() {
        readers.push(format!(
            "{} other readers: {} ({} bytes)",
            rest.len(),
            rest.iter().map(|(_, (n, _))| n).sum::<u64>(),
            rest.iter().map(|(_, (_, b))| b).sum::<u64>()
        ));
    }
    tracing::debug!(
        "the fed graphics heap's reads at lists' submissions per frame: {:.1} ranges ({:.2} MB) of binds compared with \
         what went up, {:.2} differing ({:.1} bytes), {:.2} of them in the transient pool; not compared: {:.1} asks with \
         no size, {:.1} of what the card writes or of a whole copy, {:.1} wider than {} bytes, {:.2} ranges cut for the \
         card's own memory, {:.2} not readable; differing since the last line, by reader (ranges, not per frame): [{}]; \
         said in full since the start {} (at most {} apart ones of each part between two lines)",
        r[reads::RANGES],
        r[reads::BYTES] / 1e6,
        r[reads::DIFFER],
        r[reads::DIFFER_BYTES],
        r[reads::DIFFER_TRANSIENT],
        r[reads::NO_SIZE],
        r[reads::KIND],
        r[reads::WIDE],
        reads::WIDEST,
        r[reads::OWN],
        r[reads::UNREAD],
        readers.join(", "),
        READS_SAID.lock().unwrap_or_else(|e| e.into_inner()).0.len(),
        reads::SAID_MOST,
    );
    READS_SAID.lock().unwrap_or_else(|e| e.into_inner()).1.clear();
    let settled = std::mem::take(&mut *SETTLED.lock().unwrap_or_else(|e| e.into_inner()));
    let settled: Vec<String> = settled
        .iter()
        .map(|&((part, late, held), n)| {
            format!(
                "{part}, lists submitted {}{}: before their flights landed {}/{}, after and before the next flip {}/{}, by \
                 flip {FOLLOW_FLIPS} {}/{}, not stated {}",
                if late { "after a flip since their recording" } else { "in the frame they were recorded in" },
                if held { ", released parts" } else { "" },
                n[0],
                n[1],
                n[2],
                n[3],
                n[4],
                n[5],
                n[6],
            )
        })
        .collect();
    tracing::debug!(
        "the fed graphics heap's differing ranges settled since the last line (ranges, not per frame), by the first \
         announcement after the submission that covered the first byte of their first run of differing bytes, the \
         same/other bytes as title memory held there at the submission: [{}]; {} differing ranges not followed",
        settled.join("; "),
        UNFOLLOWED.swap(0, Ordering::Relaxed),
    );
}

/// For the frame line, when the heap is fed: per frame, the copies queued
/// and their megabytes by [`Event`], the ranges refused and dropped, and
/// the microseconds announcements held the feed's lock. (What the copy
/// queue was sent, and the submissions put behind it: `crate::host`
/// `copy_line`.)
pub(crate) fn line(frames: f64) {
    direct::line(frames);
    lost::second();
    amdsame::line();
    let mut c: [u64; 2 * EVENTS + 6] = std::array::from_fn(|i| COUNTS[i].swap(0, Ordering::Relaxed));
    for shard in shards() {
        let mut s = shard.lock().unwrap_or_else(|e| e.into_inner());
        for (sum, n) in c.iter_mut().zip(std::mem::replace(&mut s.counts, [0; 2 * EVENTS + 6])) {
            *sum += n;
        }
    }
    if !made() {
        return;
    }
    let n = |v: u64| v as f64 / frames;
    let mb = |v: u64| v as f64 / 1e6 / frames;
    let e = |event: Event| (n(c[2 * event as usize]), mb(c[2 * event as usize + 1]));
    let [w, f, r, k, t, m, p, i, l] = [
        Event::WriteBack,
        Event::Flip,
        Event::TransientRelease,
        Event::TransientKick,
        Event::TransientRetired,
        Event::Material,
        Event::RecordPool,
        Event::InstanceLists,
        Event::Layer,
    ]
    .map(e);
    // With `CMAC_CARD_TIMES` an INFO line, as the copy queue's is
    // (`crate::host::copy_line`): a release build's log stops at INFO, and
    // this is the line that says which announcements the megabytes are of
    // (2026-12-18).
    macro_rules! feed_say {
        ($($t:tt)*) => {
            if crate::cardzones::times() { tracing::info!($($t)*) } else { tracing::debug!($($t)*) }
        };
    }
    feed_say!(
        "the fed graphics heap per frame: copies queued (MB) at cache write-backs {:.1} ({:.2}), the frame heaps' flip \
         {:.1} ({:.2}), transient releases {:.1} ({:.2}), transient kicks {:.1} ({:.2}), retired transient pages still held at an \
         enqueue {:.1} ({:.2}), the material constants {:.1} \
         ({:.2}), the record pool {:.1} ({:.2}), views' instance lists {:.1} ({:.2}), writes of ours {:.1} ({:.2}); ranges refused in the card's own \
         memory {:.2} ({:.3} MB), dropped before \
         the card buffer was made {:.2} ({:.3} MB); the feed's lock held by announcements {:.0} microseconds; reads of \
         title memory that faulted {:.2}",
        w.0,
        w.1,
        f.0,
        f.1,
        r.0,
        r.1,
        k.0,
        k.1,
        t.0,
        t.1,
        m.0,
        m.1,
        p.0,
        p.1,
        i.0,
        i.1,
        l.0,
        l.1,
        n(c[REFUSED]),
        mb(c[REFUSED + 1]),
        n(c[DROPPED]),
        mb(c[DROPPED + 1]),
        n(c[HELD_US]),
        n(c[FAULTED]),
    );
    crate::sameness::line(frames);
    lie_line(frames);
}

/// How the copies of the sends since the last line lie in the card buffer
/// ([`lie`]): sends, their copies; of the copies, sorted by where they go
/// in their send and each held against the furthest byte those before it
/// reach, those that begin before it, at it (and of these, those whose
/// upload piece also begins where that copy's ends), within [`LIE_NEAR`]
/// bytes behind it and those bytes, within [`LIE_CLOSE`] and those bytes,
/// and further.
static LIE: [AtomicU64; 10] = [const { AtomicU64::new(0) }; 10];
const LIE_NEAR: u64 = 64;
const LIE_CLOSE: u64 = 4096;

/// Counts how the copies of one send lie in the card buffer ([`LIE`]), for
/// what fewer and larger copies could be: copies that touch are one copy
/// if their upload pieces touch as well; copies with a gap between are one
/// only by a copy that writes the gap too.
fn lie(queued: &[Queued]) {
    let mut order: Vec<&Queued> = queued.iter().collect();
    order.sort_unstable_by_key(|q| q.at);
    let mut counts = [0u64; 10];
    (counts[0], counts[1]) = (1, order.len() as u64);
    // The copy before that reaches furthest.
    let mut reach: Option<&Queued> = None;
    for q in order {
        if let Some(r) = reach {
            let end = r.at + r.len;
            match q.at.checked_sub(end) {
                None => counts[2] += 1,
                Some(0) => {
                    counts[3] += 1;
                    counts[4] += u64::from(q.buffer == r.buffer && q.offset == r.offset + r.len);
                }
                Some(gap) if gap <= LIE_NEAR => (counts[5], counts[6]) = (counts[5] + 1, counts[6] + gap),
                Some(gap) if gap <= LIE_CLOSE => (counts[7], counts[8]) = (counts[7] + 1, counts[8] + gap),
                Some(_) => counts[9] += 1,
            }
            if q.at + q.len <= end {
                continue;
            }
        }
        reach = Some(q);
    }
    for (sum, n) in LIE.iter().zip(counts) {
        sum.fetch_add(n, Ordering::Relaxed);
    }
}

/// Behind [`line`], where sends were counted ([`lie`]).
fn lie_line(frames: f64) {
    let c = LIE.each_ref().map(|c| c.swap(0, Ordering::Relaxed) as f64 / frames);
    if c[0] == 0.0 {
        return;
    }
    tracing::info!(
        "the fed graphics heap's copies by where they lie (CMAC_CARD_TIMES), per frame: {:.1} sends of {:.1} copies; sorted by where they go in their send, each against the furthest byte those before it reach: {:.1} begin          before it, {:.1} at it ({:.1} of them with their upload pieces touching too), {:.1} within {LIE_NEAR} bytes          behind it ({:.0} bytes between), {:.1} within {LIE_CLOSE} ({:.1} KB between), {:.1} further; the first of          each send and those further make {:.1} blocks",
        c[0],
        c[1],
        c[2],
        c[3],
        c[4],
        c[5],
        c[6],
        c[7],
        c[8] / 1e3,
        c[9],
        c[0] + c[9],
    );
}

/// Whether copies wait for a submission ([`send`]).
pub(crate) fn queued() -> bool {
    QUEUED.load(Ordering::Acquire)
}

/// Invokes `on_taken(arena)` once per original staging cut represented by
/// `queued` (accounting for coalesced [`Queued::pieces`]).
fn take_queued_pieces<T>(
    queued: &[T],
    mut arena_and_pieces: impl FnMut(&T) -> (Option<usize>, u32),
    mut on_taken: impl FnMut(Option<usize>),
) {
    for q in queued {
        let (arena, pieces) = arena_and_pieces(q);
        for _ in 0..pieces {
            on_taken(arena);
        }
    }
}

/// Called with no lock of the feed's or a shard's held; upload memory not yet made is
/// made here (`made`), under the coalescer's lock alone, which only the submitting thread
/// takes (2026-12-10).
fn coalesce_shards(sc: &mut SubmitCoalescer, queued: &mut Vec<Queued>, heap_start: usize, number: u64, made: &mut Option<Made>) {
    if sc.coalesce.writes.is_empty() && sc.coalesce.lost.is_empty() {
        return;
    }
    let own_gen = CARDS_OWN_GEN.load(Ordering::Acquire);
    if sc.cards_own_gen != own_gen {
        // Taken after the generation was read: no older than it.
        sc.cards_own = CARDS_OWN.read().unwrap_or_else(|e| e.into_inner()).clone();
        sc.cards_own_gen = own_gen;
    }
    let SubmitCoalescer { staging, coalesce, cards_own, .. } = sc;
    let cards_own: &[(usize, usize)] = cards_own.as_deref().map_or(&[], Vec::as_slice);
    // As the feed's flush: no gap is bridged before the card's own ranges
    // are known.
    let max_gap = if cards_own.is_empty() { 0 } else { direct::bridge(coalesce_gap()) };
    // 2026-12-22. Small writes an earlier submission had no upload memory for
    // go up with this one, read again ([`retake`]); their scratch is the entry
    // behind every shard's, which `coalesce_done` empties as the others.
    // (Not at every submission since 2026-12-30: each read them all again only
    // to be refused again.)
    let waited = coalesce.lost.len();
    let again = waited != 0 && LOST.due() != 0;
    // (A retry only where this submission has no small writes of its own.)
    let retry = again && coalesce.writes.is_empty();
    if waited > JOIN_OVER && !again {
        join(&mut coalesce.lost);
    }
    if again {
        if coalesce.scratch_pool.len() <= MAX_SHARDS {
            coalesce.scratch_pool.resize_with(MAX_SHARDS + 1, Vec::new);
        }
        retake(
            &mut coalesce.lost,
            heap_start,
            cards_own,
            MAX_SHARDS,
            &mut coalesce.scratch_pool[MAX_SHARDS],
            &mut coalesce.writes,
            &mut |src, dst, len| take_unannounced(heap_start, src, dst, len),
        );
    }
    let (mut cut, mut refused) = (false, false);
    coalesce_into(
        coalesce,
        queued,
        |q: &Queued| (q.seq, q.at, q.len),
        heap_start,
        cards_own,
        max_gap,
        &mut |src, dst, len| take_unannounced(heap_start, src, dst, len),
        &mut |seq, at, len| {
            let piece = loop {
                match staging.cut_from(len as u64, made) {
                    Ok(piece) => break piece,
                    // (Refused once in this submission: not asked for again in it.)
                    Err(_) if refused => return None,
                    Err(want) => {
                        drop(made.take());
                        let make = || if retry { crate::cardmem::commit::retrying(|| want.make()) } else { want.make() };
                        #[cfg(not(test))]
                        let more = make();
                        #[cfg(test)]
                        let more = if crate::cardmem::commit::refusing() { None } else { make() };
                        match more {
                            Some(m) => *made = Some(m),
                            None => {
                                no_upload_memory();
                                refused = true;
                                return None;
                            }
                        }
                    }
                }
            };
            cut = true;
            let Piece { buffer, offset, data, arena } = piece;
            staging.taken(arena, number);
            Some((Queued { seq, buffer, offset, arena, at, len: len as u64, pieces: 1 }, data))
        },
    );
    told_of_lost(&LOST, coalesce.lost.len(), waited, again, cut, refused);
}

/// Tells `gate` what became of a submission's small writes: `lost` have no upload memory
/// now, `waited` had none before it, and were read `again` or not; some was `cut`, and
/// some was `refused`.
fn told_of_lost(gate: &Gate, lost: usize, waited: usize, again: bool, cut: bool, refused: bool) {
    if again {
        gate.tried(!refused, lost);
    } else if refused {
        gate.refused(lost);
    } else if waited != 0 && cut {
        // The writes since had some: those that wait are read again with the next one.
        gate.room();
    }
}

/// Drains `pending_small` into `queued` (allocating upload memory unlocked if
/// needed) and returns `(queued, card_buffer)` for submission `number`.
///
/// With the shards: the shards' queues are taken too, the generation moved on with them
/// all held and the feed's lock held as well (no announcement of either way is between
/// its count and its queueing); their small writes are coalesced with every lock let go;
/// and the copies are handed out only once every writer of that generation has taken its
/// bytes ([`writers_done`]).
fn drain_for_send(number: u64) -> Option<(Vec<Queued>, ID3D12Resource)> {
    use crate::submitzones::parts::{Part, timed};
    // (First, with no lock of the feed's held: they are queued for this one.)
    announce_again(|at, len| crate::cardmem::commit::retrying(|| written(at, len, Event::Layer)));
    let mut made: Option<Made> = None;
    let (mut guard, held) = loop {
        let mut guard = feed();
        let held = std::time::Instant::now();
        let Err(want) = guard.flush_pending(&mut made) else {
            break (guard, held);
        };
        drop(guard);
        count(HELD_US, held.elapsed().as_micros() as u64);
        drop(made.take());
        if let Some(m) = want.make() {
            made = Some(m);
            continue;
        }
        no_upload_memory();
        // Preserve any remaining un-flushed `pending_small` / `scratch`
        // so the next submission retries them once upload memory frees
        // up instead of silently dropping part of the batch. Compact
        // `scratch` so bytes from already-flushed blocks do not pin
        // `SCRATCH_CAP` on subsequent small writes.
        let mut guard = feed();
        let held = std::time::Instant::now();
        if !guard.pending_small.is_empty() {
            let Feed { pending_small, scratch, .. } = &mut *guard;
            compact_pending_writes(pending_small, scratch);
        }
        break (guard, held);
    };
    QUEUED_BYTES.store(0, Ordering::Relaxed);
    // Before the shards' queues are taken with their locks: a shard that
    // queues after this sets it again under its lock.
    QUEUED.store(!guard.pending_small.is_empty(), Ordering::Release);
    // (Behind the store, as with the shards: `owe` tells of what it notes with its lock held.)
    if !REST.lock().unwrap_or_else(|e| e.into_inner()).is_empty() {
        QUEUED.store(true, Ordering::Release);
    }
    let mut queued = std::mem::take(&mut guard.queued);
    take_queued_pieces(&queued, |q| (q.arena, q.pieces), |arena| guard.staging.taken(arena, number));
    // The coalescer's lock, then every shard's, under the feed's: the one
    // order these locks are ever taken in.
    let mut shards_taken = None;
    if outside_lock() {
        let mut sc = SUBMIT_COALESCE.lock().unwrap_or_else(|e| e.into_inner());
        let generation = timed(Part::Shards, || take_all(number, &mut queued, &mut sc.coalesce));
        shards_taken = Some((sc, generation));
    }
    // (Or small writes lost before, to go up now: 2026-12-22.)
    let small =
        shards_taken.as_ref().is_some_and(|(sc, _)| !sc.coalesce.writes.is_empty() || !sc.coalesce.lost.is_empty());
    let heap = if small || !queued.is_empty() {
        guard.heap.as_ref().map(|h| (h.start, h.shadow.buffer.clone()))
    } else {
        None
    };
    drop(guard);
    count(HELD_US, held.elapsed().as_micros() as u64);
    if let Some((mut sc, generation)) = shards_taken {
        if let Some((heap_start, _)) = &heap {
            timed(Part::Coalesce, || coalesce_shards(&mut sc, &mut queued, *heap_start, number, &mut made));
        }
        coalesce_done(&mut sc.coalesce);
        // 2026-12-22. Small writes with no upload memory wait for the next
        // submission, which takes copies only when told there are some. (Set,
        // never cleared here: a shard that queued meanwhile set it too.)
        if !sc.coalesce.lost.is_empty() {
            QUEUED.store(true, Ordering::Release);
        }
        // (`CMAC_HEAP_DIRECT`: only now, each copy in `queued` has its upload
        // memory and will run. The rest keeps its stripes pending until the
        // take that goes up with it.)
        timed(Part::Marks, || direct::sent(queued.iter().map(|q| (q.at, q.len)), &sc.coalesce.lost, number, generation));
        drop(sc);
        drop(made.take());
        timed(Part::Writers, || writers_done(generation));
    }
    drop(made);
    if queued.is_empty() {
        return None;
    }
    heap.map(|(_, buffer)| (queued, buffer))
}

/// Drains queued fed-heap copies for submission `number` so `Host::submit`
/// can batch them with disjoint `small_send` copies in one `copy_send` call.
pub(crate) fn take_for_send(number: u64) -> Option<(Vec<Queued>, ID3D12Resource)> {
    let (queued, buffer) = drain_for_send(number)?;
    if crate::cardzones::times() {
        lie(&queued);
    }
    Some((queued, buffer))
}

/// Ahead of host submission `number`'s lists: every copy queued so far goes
/// to the copy queue (`Host::copy_send`), in the order queued, the staging
/// pieces taken by `number`. The submission's queue goes behind them where
/// its lists are sent (`Host::behind_copies`).
pub(crate) fn send(host: &crate::host::Host, number: u64) {
    let Some((queued, buffer)) = drain_for_send(number) else { return };
    if crate::cardzones::times() {
        lie(&queued);
    }
    // Borrow both destination (`&buffer`) and source (`&q.buffer`) via `CopyRef`
    // so `copy_send_refs` performs zero per-copy COM AddRef/Release traffic.
    let copies: Vec<CopyRef<'_>> = queued
        .iter()
        .map(|q| CopyRef {
            class: CopyClass::Heap,
            to: &buffer,
            from: &q.buffer,
            offset: q.offset,
            at: q.at,
            len: q.len,
        })
        .collect();
    host.copy_send_refs(number, &copies);
    // A buffer of its own is kept until this submission has finished (its
    // queue ran behind the copy); an arena's piece by its arena.
    for q in queued {
        if q.owns_buffer()
            && let Some(buffer) = keep_upload(q.buffer, number)
        {
            crate::host::retire(buffer);
        }
    }
}

#[cfg(test)]
mod coalesce_tests {
    use super::*;

    #[test]
    fn coalesces_overlapping_touching_and_nearby_outside_cards_own() {
        let heap_start = 0x1000_0000usize;
        let cards_own = vec![(heap_start + 500, heap_start + 600)];
        let mut writes = vec![
            SmallWrite { at: 0, scratch_off: 0, len: 64 },
            // Overlaps first write (later scratch_off wins)
            SmallWrite { at: 32, scratch_off: 64, len: 64 },
            // Gap of 128 bytes (<= 512, outside cards_own) -> merges
            SmallWrite { at: 224, scratch_off: 128, len: 64 },
            // Gap crosses cards_own [500, 600) -> MUST NOT merge
            SmallWrite { at: 620, scratch_off: 192, len: 32 },
            // Touching [620, 652) -> merges
            SmallWrite { at: 652, scratch_off: 224, len: 32 },
            // Gap > 512 -> separate block
            SmallWrite { at: 2000, scratch_off: 256, len: 16 },
        ];
        let mut blocks = Vec::new();
        coalesce_spans_into(&mut writes, heap_start, &cards_own, 512, MAX_SPAN_BYTES, MAX_BRIDGED_GAP_BYTES, &mut blocks);
        assert_eq!(blocks.len(), 3);
        assert_eq!((blocks[0].start, blocks[0].end, blocks[0].has_overlap), (0, 288, true));
        assert_eq!(
            writes[blocks[0].first..blocks[0].first + blocks[0].count]
                .iter()
                .map(|w| w.scratch_off)
                .collect::<Vec<_>>(),
            vec![0, 64, 128]
        );
        assert_eq!((blocks[1].start, blocks[1].end, blocks[1].has_overlap), (620, 684, false));
        assert_eq!(
            writes[blocks[1].first..blocks[1].first + blocks[1].count]
                .iter()
                .map(|w| w.scratch_off)
                .collect::<Vec<_>>(),
            vec![192, 224]
        );
        assert_eq!((blocks[2].start, blocks[2].end, blocks[2].has_overlap), (2000, 2016, false));
    }

    #[test]
    fn assemble_block_replays_snapshots_chronologically_and_bridges_gaps() {
        let heap_start = 0x2000_0000usize;
        // Simulated CPU title memory (mutated after snapshots to prove snapshot isolation).
        let mut title_mem = [0xAAu8; 64];
        // cards_own covers [40, 48): must never be bridged or read.
        let cards_own = vec![(heap_start + 40, heap_start + 48)];
        let mut scratch = Vec::new();
        let mut push_write = |at: u64, bytes: &[u8]| -> SmallWrite {
            let off = scratch.len() as u32;
            scratch.extend_from_slice(bytes);
            SmallWrite { at, scratch_off: off, len: bytes.len() as u32 }
        };
        // 0: [0..8) = 0x11
        let w0 = push_write(0, &[0x11; 8]);
        // 1: [4..12) = 0x22 (overlaps w0 on [4..8), must win)
        let w1 = push_write(4, &[0x22; 8]);
        // gap [12..20) in CPU title_mem = 0x77 (outside cards_own)
        title_mem[12..20].fill(0x77);
        // 2: [20..28) = 0x33
        let w2 = push_write(20, &[0x33; 8]);
        // 3: late write landing inside the gap [14..18) = 0x44 (must override gap read!)
        let w3 = push_write(14, &[0x44; 4]);
        // Touching write [28..32) = 0x55
        let w4 = push_write(28, &[0x55; 4]);
        // Separate write after cards_own [50..54) = 0x66
        let w5 = push_write(50, &[0x66; 4]);

        // Mutate title_mem at snapshotted offsets to prove snapshots (not live memory) win.
        title_mem[0..12].fill(0xEE);
        title_mem[14..18].fill(0xEE);
        title_mem[20..32].fill(0xEE);

        let mut writes = vec![w0, w1, w2, w3, w4, w5];
        let mut blocks = Vec::new();
        coalesce_spans_into(&mut writes, heap_start, &cards_own, 64, MAX_SPAN_BYTES, MAX_BRIDGED_GAP_BYTES, &mut blocks);
        assert_eq!(blocks.len(), 2, "cards_own must split the two blocks");
        assert_eq!((blocks[0].start, blocks[0].end), (0, 32));
        assert_eq!((blocks[1].start, blocks[1].end), (50, 54));

        let mut out = Vec::new();
        let mut gap_reads = Vec::new();
        let group = &mut writes[blocks[0].first..blocks[0].first + blocks[0].count];
        assemble_block(blocks[0].start, blocks[0].end, group, &scratch, &mut out, |at, dst| {
            gap_reads.push((at, at + dst.len() as u64));
            dst.copy_from_slice(&title_mem[at as usize..at as usize + dst.len()]);
        });
        // Only uncovered gaps [12..14) and [18..20) are read from title_mem (never [40..48)).
        assert_eq!(gap_reads, vec![(12, 14), (18, 20)]);
        let mut expected = Vec::new();
        expected.extend_from_slice(&[0x11; 4]); // [0..4)
        expected.extend_from_slice(&[0x22; 8]); // [4..12) w1 overwrote w0 on [4..8)
        expected.extend_from_slice(&[0x77; 2]); // [12..14) bridged gap from title_mem
        expected.extend_from_slice(&[0x44; 4]); // [14..18) w3 snapshot wins over title_mem
        expected.extend_from_slice(&[0x77; 2]); // [18..20) bridged gap from title_mem
        expected.extend_from_slice(&[0x33; 8]); // [20..28) w2
        expected.extend_from_slice(&[0x55; 4]); // [28..32) w4 touching
        assert_eq!(out, expected);
    }

    #[test]
    fn caps_coalesced_span_and_total_bridged_gap_budget() {
        let heap_start = 0x3000_0000usize;
        // 2,000 sparse 1-byte writes separated by COALESCE_GAP (512 B):
        // without caps this would amplify 2 KiB of scratch into a ~1 MiB single span!
        let mut writes: Vec<SmallWrite> = (0..2000u32)
            .map(|i| SmallWrite { at: u64::from(i) * (COALESCE_GAP + 1), scratch_off: i, len: 1 })
            .collect();
        let max_span = 64 << 10;
        let max_total_gap = 128 << 10;
        let mut blocks = Vec::new();
        coalesce_spans_into(&mut writes, heap_start, &[], COALESCE_GAP, max_span, max_total_gap, &mut blocks);
        let mut total_gap = 0u64;
        for b in &blocks {
            assert!(b.end - b.start <= max_span, "span {} exceeded cap {}", b.end - b.start, max_span);
            let group = &writes[b.first..b.first + b.count];
            let payload: u64 = group.iter().map(|w| u64::from(w.len)).sum();
            total_gap += (b.end - b.start).saturating_sub(payload);
        }
        assert!(total_gap <= max_total_gap, "total bridged gap {total_gap} exceeded budget {max_total_gap}");
        assert!(blocks.len() > 2, "sparse writes must split once span/gap caps are hit");
    }

    #[test]
    fn pending_metadata_cap_bounds_sparse_one_byte_writes() {
        // The predicate `queue()` uses: the count cap flips exactly at
        // `MAX_PENDING_WRITES`, the scratch cap still bounds payload bytes.
        assert!(!pending_over_cap(MAX_PENDING_WRITES - 1, 0, 1));
        assert!(pending_over_cap(MAX_PENDING_WRITES, 0, 1));
        assert!(!pending_over_cap(0, SCRATCH_CAP - 1, 1));
        assert!(pending_over_cap(0, SCRATCH_CAP, 1));

        // Adversarial feed: 1-byte writes 514 B apart (gap 513 > COALESCE_GAP),
        // so none merge and each one needs its own `CoalescedBlock`. 16,384
        // writes is two full cap windows plus change.
        let step = COALESCE_GAP + 2;
        let mut pending: Vec<SmallWrite> = Vec::new();
        let mut scratch: Vec<u8> = Vec::new();
        let mut peak_writes = 0usize;
        let mut peak_metadata = 0usize;
        let mut flushes = 0usize;
        for i in 0..(MAX_PENDING_WRITES as u64 * 2) {
            if pending_over_cap(pending.len(), scratch.len(), 1) {
                // What `flush_pending` plans before handing blocks to staging.
                let mut blocks = Vec::new();
                coalesce_spans_into(
                    &mut pending,
                    0,
                    &[],
                    COALESCE_GAP,
                    MAX_SPAN_BYTES,
                    MAX_BRIDGED_GAP_BYTES,
                    &mut blocks,
                );
                assert_eq!(blocks.len(), pending.len(), "sparse writes must not merge");
                let retained = pending.len() * std::mem::size_of::<SmallWrite>()
                    + blocks.len() * std::mem::size_of::<CoalescedBlock>();
                assert!(retained <= 1 << 20, "flush metadata {retained} B over 1 MiB");
                pending.clear();
                scratch.clear();
                flushes += 1;
            }
            let off = scratch.len() as u32;
            scratch.push(0);
            pending.push(SmallWrite { at: i * step, scratch_off: off, len: 1 });
            peak_writes = peak_writes.max(pending.len());
            assert!(pending.len() <= MAX_PENDING_WRITES, "buffered {} writes over the cap", pending.len());
            // Worst-case plan for this buffered state: one block per write.
            let metadata = pending.len()
                * (std::mem::size_of::<SmallWrite>() + std::mem::size_of::<CoalescedBlock>());
            peak_metadata = peak_metadata.max(metadata);
            assert!(metadata <= 1 << 20, "buffered metadata {metadata} B over 1 MiB");
        }
        assert_eq!(peak_writes, MAX_PENDING_WRITES, "the cap must actually be reached");
        assert_eq!(flushes, 1, "two cap windows need exactly one early flush");
        assert_eq!(
            peak_metadata,
            MAX_PENDING_WRITES
                * (std::mem::size_of::<SmallWrite>() + std::mem::size_of::<CoalescedBlock>())
        );
        assert_eq!(peak_metadata, 458_752, "x64 metadata budget changed");
    }

    #[test]
    fn retry_after_partial_flush_preserves_chronological_order() {
        let heap_start = 0x4000_0000usize;
        let mut scratch = Vec::new();
        let mut pending = Vec::new();
        let push = |pending: &mut Vec<SmallWrite>, scratch: &mut Vec<u8>, at: u64, bytes: &[u8]| {
            let off = scratch.len() as u32;
            scratch.extend_from_slice(bytes);
            pending.push(SmallWrite { at, scratch_off: off, len: bytes.len() as u32 });
        };
        // 3 early blocks that will "flush" before Err(want)
        push(&mut pending, &mut scratch, 0, &[0x01; 16]);
        push(&mut pending, &mut scratch, 2000, &[0x02; 16]);
        push(&mut pending, &mut scratch, 4000, &[0x03; 16]);
        // 2 later blocks that stay pending after Err(want)
        push(&mut pending, &mut scratch, 10_000, &[0xAA; 16]);
        push(&mut pending, &mut scratch, 20_000, &[0xBB; 16]);

        let mut blocks = Vec::new();
        coalesce_spans_into(&mut pending, heap_start, &[], 0, MAX_SPAN_BYTES, MAX_BRIDGED_GAP_BYTES, &mut blocks);
        assert_eq!(blocks.len(), 5);
        // Simulate Err(want) on block index 3: keep remaining tail [3..].
        retain_unflushed_writes(&mut pending, blocks[3].first);
        assert_eq!(pending.len(), 2);

        // While the Feed lock is dropped for want.make(), another thread writes
        // newer bytes overlapping the pending write at 10_000.
        push(&mut pending, &mut scratch, 10_000, &[0xCC; 16]);

        coalesce_spans_into(&mut pending, heap_start, &[], 0, MAX_SPAN_BYTES, MAX_BRIDGED_GAP_BYTES, &mut blocks);
        assert_eq!(blocks.len(), 2);
        assert_eq!((blocks[0].start, blocks[0].end, blocks[0].has_overlap), (10_000, 10_016, true));

        let mut out = Vec::new();
        let group = &mut pending[blocks[0].first..blocks[0].first + blocks[0].count];
        assemble_block(blocks[0].start, blocks[0].end, group, &scratch, &mut out, |_, _| unreachable!());
        assert_eq!(out, vec![0xCCu8; 16], "newer write arriving during retry must beat older pending snapshot");
    }

    #[test]
    fn overlapping_writes_across_max_span_boundary_keep_last_writer_wins() {
        let heap_start = 0x5000_0000usize;
        let max_span = 128u64;
        let mut scratch = Vec::new();
        let mut push = |at: u64, bytes: &[u8]| -> SmallWrite {
            let off = scratch.len() as u32;
            scratch.extend_from_slice(bytes);
            SmallWrite { at, scratch_off: off, len: bytes.len() as u32 }
        };
        // Older write straddling the max_span boundary [104..144) = 0x11
        let w_old = push(104, &[0x11; 40]);
        // Leading write [0..96) = 0x22
        let w_head = push(0, &[0x22; 96]);
        // Newer write [96..120) = 0x99 (touching w_head, overlapping w_old on [104..120))
        let w_new = push(96, &[0x99; 24]);

        let mut writes = vec![w_old, w_head, w_new];
        let mut blocks = Vec::new();
        coalesce_spans_into(&mut writes, heap_start, &[], 0, max_span, MAX_BRIDGED_GAP_BYTES, &mut blocks);

        // Emitted blocks must be strictly disjoint so copy_runs never reorders overlaps.
        for pair in blocks.windows(2) {
            assert!(pair[0].end <= pair[1].start, "emitted blocks overlapped: {:?} vs {:?}", pair[0], pair[1]);
        }

        // Apply all blocks sequentially to a simulated GPU buffer and verify byte-for-byte result.
        let mut gpu = [0u8; 160];
        let mut out = Vec::new();
        for b in &blocks {
            let group = &mut writes[b.first..b.first + b.count];
            assemble_block(b.start, b.end, group, &scratch, &mut out, |_, _| unreachable!());
            gpu[b.start as usize..b.end as usize].copy_from_slice(&out);
        }
        assert_eq!(&gpu[0..96], &[0x22; 96]);
        assert_eq!(&gpu[96..120], &[0x99; 24], "newer write must win over older write on [104..120)");
        assert_eq!(&gpu[120..144], &[0x11; 24]);
    }

    #[test]
    fn zero_max_gap_merges_only_overlapping_and_touching() {
        let heap_start = 0x6000_0000usize;
        let mut writes = vec![
            SmallWrite { at: 0, scratch_off: 0, len: 32 },
            SmallWrite { at: 16, scratch_off: 32, len: 32 },  // overlaps -> merges
            SmallWrite { at: 48, scratch_off: 64, len: 16 },  // touching -> merges
            SmallWrite { at: 65, scratch_off: 80, len: 16 },  // 1-byte gap -> MUST NOT merge when max_gap == 0
        ];
        let mut blocks = Vec::new();
        coalesce_spans_into(&mut writes, heap_start, &[], 0, MAX_SPAN_BYTES, MAX_BRIDGED_GAP_BYTES, &mut blocks);
        assert_eq!(blocks.len(), 2);
        assert_eq!((blocks[0].start, blocks[0].end, blocks[0].has_overlap), (0, 64, true));
        assert_eq!((blocks[1].start, blocks[1].end, blocks[1].has_overlap), (65, 81, false));
    }

    #[test]
    fn compact_pending_reclaims_flushed_scratch_and_preserves_order() {
        let mut scratch = Vec::new();
        scratch.extend_from_slice(&[0xFF; 100]); // dead flushed bytes [0..100)
        let off1 = scratch.len() as u32;
        scratch.extend_from_slice(&[0x11; 8]);
        scratch.extend_from_slice(&[0xEE; 50]); // dead flushed bytes
        let off2 = scratch.len() as u32;
        scratch.extend_from_slice(&[0x22; 12]);

        // Unsorted by scratch_off (e.g. after coalesce_spans_into sorted by `at`)
        let mut pending = vec![
            SmallWrite { at: 10, scratch_off: off2, len: 12 },
            SmallWrite { at: 500, scratch_off: off1, len: 8 },
        ];
        compact_pending_writes(&mut pending, &mut scratch);
        assert_eq!(scratch.len(), 20);
        assert_eq!(pending[0], SmallWrite { at: 500, scratch_off: 0, len: 8 });
        assert_eq!(pending[1], SmallWrite { at: 10, scratch_off: 8, len: 12 });
        assert_eq!(&scratch[0..8], &[0x11; 8]);
        assert_eq!(&scratch[8..20], &[0x22; 12]);
    }

    #[test]
    fn pending_conflicts_skips_disjoint_large_writes_and_catches_overlap_or_gap() {
        let pending = vec![
            SmallWrite { at: 1000, scratch_off: 0, len: 64 },
            SmallWrite { at: 5000, scratch_off: 64, len: 32 },
        ];
        // Far away in both directions -> no flush needed (O(1) envelope skip)
        assert!(!pending_conflicts(&pending, 1000, 5032, 20_000, 30_000, 512));
        assert!(!pending_conflicts(&pending, 1000, 5032, 0, 400, 512));
        // Strictly outside pad (1064 + 512 = 1576) -> no conflict
        assert!(!pending_conflicts(&pending, 1000, 5032, 1576, 4488, 512));
        // Within pad of [1000, 1064) -> conflict
        assert!(pending_conflicts(&pending, 1000, 5032, 1500, 4000, 512));
        // Direct overlap with [5000, 5032) even with pad == 0 -> conflict
        assert!(pending_conflicts(&pending, 1000, 5032, 5016, 12_000, 0));
    }

    #[test]
    fn long_overlap_chain_stays_within_max_span_and_preserves_order() {
        let heap_start = 0x7000_0000usize;
        let max_span = 128u64;
        let mut scratch = Vec::new();
        let mut writes = Vec::new();
        let mut expected = vec![0u8; 512];

        // Build an overlapping staircase [0..448) > 3 * max_span, then add an
        // older write straddling a split boundary followed by a newer override.
        for i in 0..27u64 {
            let at = i * 16;
            let val = (i as u8).wrapping_add(1);
            let bytes = [val; 32];
            let off = scratch.len() as u32;
            scratch.extend_from_slice(&bytes);
            writes.push(SmallWrite { at, scratch_off: off, len: 32 });
            expected[at as usize..at as usize + 32].fill(val);
        }
        // Newer write straddling the 128-byte and 256-byte boundaries ([120..264)).
        let override_bytes = [0xFEu8; 144];
        let off = scratch.len() as u32;
        scratch.extend_from_slice(&override_bytes);
        writes.push(SmallWrite { at: 120, scratch_off: off, len: 144 });
        expected[120..264].fill(0xFE);

        let mut blocks = Vec::new();
        coalesce_spans_into(&mut writes, heap_start, &[], 0, max_span, MAX_BRIDGED_GAP_BYTES, &mut blocks);
        assert!(blocks.len() >= 4, "long overlap chain must split into <= max_span windows");
        for pair in blocks.windows(2) {
            assert!(pair[0].end <= pair[1].start, "split blocks overlapped: {:?} vs {:?}", pair[0], pair[1]);
        }

        let mut gpu = vec![0u8; 512];
        let mut out = Vec::new();
        for b in &blocks {
            assert!(b.end - b.start <= max_span, "span {} exceeded cap {max_span}", b.end - b.start);
            let group = &mut writes[b.first..b.first + b.count];
            assemble_block(b.start, b.end, group, &scratch, &mut out, |_, _| unreachable!());
            gpu[b.start as usize..b.end as usize].copy_from_slice(&out);
        }
        assert_eq!(gpu, expected);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn old_outside(from: usize, to: usize, skip: &[(usize, usize)]) -> Vec<(usize, usize)> {
        let mut out = Vec::new();
        let mut at = from;
        for &(a, b) in skip.iter().filter(|&&(a, b)| a < to && b > from) {
            if a > at {
                out.push((at, a));
            }
            at = at.max(b);
        }
        if at < to {
            out.push((at, to));
        }
        out
    }

    #[test]
    fn queued_copies_go_early_from_the_threshold_on_and_not_before() {
        // Small batches wait for the next submission; a frame's 22-25 MB
        // goes in many early sends.
        assert!(!early_due(0));
        assert!(!early_due(EARLY_BYTES - 1));
        assert!(early_due(EARLY_BYTES));
        // (Checked when compiled, as clippy asks of constant assertions; 2026-12-12, round 8.)
        const { assert!(EARLY_BYTES >= 64 << 10 && EARLY_BYTES <= 4 << 20) };
        const { assert!(25_000_000 / EARLY_BYTES >= 8) };
    }

    #[test]
    fn draw_record_snapshots_preserve_order_bounds_and_full_shard_fallback() {
        let mut shard = Shard::new();
        let mut source = [0x73u8; 128];
        let base = source.as_ptr() as usize;
        assert!(shard.snapshot(3, base, base + 16, 92, Event::WriteBack));
        source.fill(0x91);
        assert!(shard.snapshot(3, base, base + 8, 92, Event::WriteBack));
        assert_eq!(&shard.scratch[..92], &[0x73; 92]);
        assert_eq!(&shard.scratch[92..], &source[8..100]);
        let writes = &shard.pending_small;
        assert_eq!(writes.len(), 2);
        assert!(writes[0].seq < writes[1].seq);
        assert_eq!((writes[0].at, writes[0].shard, writes[0].scratch_off), (16, 3, 0));
        assert_eq!((writes[1].at, writes[1].shard, writes[1].scratch_off), (8, 3, 92));
        assert_eq!(small_bounds(writes), (8, 108));
        shard.scratch.resize(SHARD_SCRATCH_CAP - 92, 0);
        assert!(shard.snapshot(3, base, base, 92, Event::WriteBack));
        assert!(!shard.snapshot(3, base, base, 1, Event::WriteBack));
        assert_eq!(shard.pending_small.len(), 3);
        assert_eq!(shard.scratch.len(), SHARD_SCRATCH_CAP);
        let at = 2 * Event::WriteBack as usize;
        assert_eq!(&shard.counts[at..at + 2], &[3, 276]);
        // Ours: bounded by count too.
        let one = shard.pending_small[0];
        shard.scratch.clear();
        shard.pending_small.resize(MAX_PENDING_WRITES, one);
        assert!(!shard.snapshot(3, base, base, 1, Event::WriteBack));
    }

    #[test]
    fn partition_reports_only_an_actual_sort_and_borrows_unobstructed_card_ranges() {
        let write = |at: u64, len: u16| ShardedSmallWrite { at, seq: at, scratch_off: 0, len, shard: 0 };
        let span = |q: &(u64, u64, u64)| *q;
        let mut writes = [32, 8, 24].map(|at| write(at, 4)).to_vec();
        let (mut overlap, mut clusters, mut seqs) = (Vec::new(), Vec::new(), Vec::new());
        for (lo, hi, sorted) in [(64, 80, false), (16, 20, false), (8, 10, true), (0, 48, false)] {
            let larges = [(7, lo, hi - lo)];
            let bounds = small_bounds(&writes);
            assert_eq!(
                partition_overlapping_small_writes(&larges, span, bounds, &mut writes, &mut clusters, &mut overlap, &mut seqs),
                sorted,
                "{lo}..{hi}"
            );
            if sorted {
                assert_eq!(writes.iter().map(|w| w.at).collect::<Vec<_>>(), [24, 32]);
                assert_eq!(seqs, [7]);
            }
        }
        assert!(writes.is_empty());
        let cards = [(110, 112), (130, 140)];
        let mut out = Vec::new();
        let far = [(1, 0, 4), (2, 40, 20)];
        let barriers = build_skip_ranges(&cards, 100, &far, span, &[], (8, 36), 4, &mut out);
        assert!(std::ptr::eq(barriers, cards.as_slice()));
        assert_eq!(out.capacity(), 0);
        let extra = [write(18, 2)];
        assert_eq!(
            build_skip_ranges(&cards, 100, &far, span, &extra, (8, 36), 4, &mut out),
            [(110, 112), (118, 120), (130, 140)],
        );
    }

    #[test]
    fn partial_heap_fault_zeros_only_the_failed_snapshot_and_recovers() {
        use windows_sys::Win32::System::Memory::{
            MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_NOACCESS, PAGE_READWRITE, VirtualAlloc, VirtualFree, VirtualProtect,
        };
        const PAGE: usize = 4096;
        // SAFETY: two private pages of this test's own.
        let base = unsafe { VirtualAlloc(std::ptr::null(), 2 * PAGE, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE) }.cast::<u8>();
        assert!(!base.is_null());
        let mut old = 0;
        // SAFETY: the pages just made; only the first is read afterwards other
        // than by the guarded copy and the kernel.
        unsafe {
            base.write_bytes(0xab, PAGE);
            assert_ne!(VirtualProtect(base.add(PAGE).cast(), PAGE, PAGE_NOACCESS, &mut old), 0);
        }
        let mut scratch = vec![0x55; 3];
        append_taken(&mut scratch, base as usize, PAGE + 1);
        assert_eq!(&scratch[..3], &[0x55; 3]);
        assert!(scratch[3..].iter().all(|&b| b == 0));
        let offset = append_taken(&mut scratch, base as usize, PAGE);
        assert!(scratch[offset..].iter().all(|&b| b == 0xab));
        take_through_kernel(base as usize, scratch.as_mut_ptr(), PAGE);
        assert!(scratch[..PAGE].iter().all(|&b| b == 0xab));
        // SAFETY: this test's own pages, no longer read.
        assert_ne!(unsafe { VirtualFree(base.cast(), 0, MEM_RELEASE) }, 0);
    }

    #[test]
    fn card_ranges_merge_in_place_and_skip_disjoint_prefixes() {
        let ranges = canonical_card_ranges(&[(30, 40), (10, 20), (15, 17), (20, 23)]);
        assert!(!ranges.spilled());
        assert_eq!(ranges.as_slice(), &[(10, 23), (30, 40)]);
        assert!(canonical_card_ranges(&[(1, 1), (5, 0)]).is_empty());
        assert_eq!(intersecting_tail(23, 30, &ranges), None);
        assert_eq!(intersecting_tail(22, 22, &ranges), None);
        assert_eq!(intersecting_tail(29, 31, &ranges), Some(&ranges[1..]));
        let many = canonical_card_ranges(&[(60, 61), (50, 51), (1, 3), (7, 8), (4, 10), (30, 40), (2, 4)]);
        assert_eq!(many.as_slice(), &[(1, 10), (30, 40), (50, 51), (60, 61)]);
    }

    #[test]
    fn outside_stack_first_matches_reference_and_avoids_heap_alloc() {
        // Common no-overlap fast path: 0 heap allocation.
        let skip = [(0x1000, 0x2000), (0x5000, 0x6000)];
        let pieces = outside(0x2000, 0x5000, &skip);
        assert!(!pieces.spilled());
        assert_eq!(pieces.into_iter().collect::<Vec<_>>(), vec![(0x2000, 0x5000)]);

        // Empty range or fully skipped range.
        assert!(outside(0x1200, 0x1800, &skip).into_iter().collect::<Vec<_>>().is_empty());
        assert!(outside(0x3000, 0x3000, &skip).into_iter().collect::<Vec<_>>().is_empty());

        // Spill past OUTSIDE_INLINE (7 disjoint pieces).
        let many_skip: Vec<(usize, usize)> = (0..6).map(|i| (100 + i * 20, 110 + i * 20)).collect();
        let got: Vec<_> = outside(90, 230, &many_skip).into_iter().collect();
        let expected = old_outside(90, 230, &many_skip);
        assert_eq!(got, expected);
        assert_eq!(got.len(), 7);

        // Randomized equivalence over 500 cases.
        let mut seed = 0xCAFE_BABE_1357_2468u64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for _ in 0..500 {
            let mut skip = Vec::new();
            let mut cur = (next() % 40) as usize;
            let n = (next() % 10) as usize;
            for _ in 0..n {
                let len = 1 + (next() % 20) as usize;
                skip.push((cur, cur + len));
                cur += len + 1 + (next() % 20) as usize;
            }
            let from = (next() % 250) as usize;
            let to = from + (next() % 200) as usize;
            let pieces = outside(from, to, &skip);
            let tail = intersecting_tail(from, to, &skip).unwrap_or_default();
            assert_eq!(outside(from, to, tail).as_slice(), old_outside(from, to, &skip).as_slice());
            let got: Vec<_> = pieces.iter().copied().collect();
            let got_into: Vec<_> = pieces.into_iter().collect();
            let expected = old_outside(from, to, &skip);
            assert_eq!(got, expected, "from={from} to={to} skip={skip:?}");
            assert_eq!(got_into, expected);
        }
    }

    #[test]
    fn coalesce_span_merges_only_contiguous_arena_copies_and_tracks_pieces() {
        // Touching arena cuts merge cleanly.
        assert_eq!(can_coalesce_span(Some(0), 0, 1024, 256, 1, Some(0), 256, 1280, 512), Some(768));
        // Non-16-aligned previous length -> next staging cut padded, offset does not touch -> no merge.
        assert_eq!(can_coalesce_span(Some(0), 0, 1024, 20, 1, Some(0), 32, 1044, 16), None);
        // Destination gap -> no merge (never overwrites gap bytes).
        assert_eq!(can_coalesce_span(Some(0), 0, 1024, 256, 1, Some(0), 256, 1280 + 64, 256), None);
        // Overlapping / out-of-order destination -> no merge.
        assert_eq!(can_coalesce_span(Some(0), 0, 1024, 256, 1, Some(0), 256, 1024, 256), None);
        // Different staging arena -> no merge.
        assert_eq!(can_coalesce_span(Some(0), 0, 1024, 256, 1, Some(1), 256, 1280, 256), None);
        // Standalone upload buffer (`arena: None`) -> never merged (each must retire separately).
        assert_eq!(can_coalesce_span(None, 0, 1024, 256, 1, None, 256, 1280, 256), None);
        // Piece count saturation guard.
        assert_eq!(can_coalesce_span(Some(0), 0, 1024, 256, u32::MAX, Some(0), 256, 1280, 256), None);

        // Simulate a stream of cuts and verify total `pieces` equals total cuts (preserving Staging::waiting).
        struct FakeQueued {
            arena: Option<usize>,
            offset: u64,
            at: u64,
            len: u64,
            pieces: u32,
        }
        let mut q: Vec<FakeQueued> = Vec::new();
        let mut staging_offset = 0u64;
        let mut total_cuts = 0u32;
        for i in 0..200u64 {
            let len: u64 = if i % 11 == 0 { 20 } else { 256 };
            let at = if i % 25 == 0 { i * 1024 } else { q.last().map_or(0, |p| p.at + p.len) };
            let offset = staging_offset;
            staging_offset += len.next_multiple_of(16);
            total_cuts += 1;
            if let Some(prev) = q.last_mut()
                && let Some(merged_len) =
                    can_coalesce_span(prev.arena, prev.offset, prev.at, prev.len, prev.pieces, Some(0), offset, at, len)
            {
                prev.len = merged_len;
                prev.pieces += 1;
            } else {
                q.push(FakeQueued { arena: Some(0), offset, at, len, pieces: 1 });
            }
        }
        assert!(q.len() < 40, "expected substantial coalescing, got {} entries from 200 cuts", q.len());
        assert_eq!(q.iter().map(|e| e.pieces).sum::<u32>(), total_cuts);
    }

    #[test]
    fn staging_taken_decremented_once_per_coalesced_cut() {
        // Mirrors `Staging::cut_current` (+1 waiting per cut) and `Staging::taken`
        // (-1 waiting per call) across 2 arenas plus standalone (`arena: None`) cuts,
        // exercising the exact `take_queued_pieces` drain helper used by `take_for_send` and `send`.
        struct Entry {
            arena: Option<usize>,
            offset: u64,
            at: u64,
            len: u64,
            pieces: u32,
        }

        let mut waiting = [0u32; 2];
        let mut cuts_per_arena = [0u32; 2];
        let mut standalone_cuts = 0u32;
        let mut arena_off = [0u64; 2];
        let mut queued: Vec<Entry> = Vec::new();

        let mut push_cut = |arena: Option<usize>, at: u64, len: u64| {
            let offset = match arena {
                Some(i) => {
                    waiting[i] += 1;
                    cuts_per_arena[i] += 1;
                    let off = arena_off[i];
                    arena_off[i] += len.max(1).next_multiple_of(16);
                    off
                }
                None => {
                    standalone_cuts += 1;
                    0
                }
            };
            if let Some(prev) = queued.last_mut()
                && let Some(merged_len) =
                    can_coalesce_span(prev.arena, prev.offset, prev.at, prev.len, prev.pieces, arena, offset, at, len)
            {
                prev.len = merged_len;
                prev.pieces += 1;
            } else {
                queued.push(Entry { arena, offset, at, len, pieces: 1 });
            }
        };

        // 5 contiguous cuts in arena 0 -> coalesced into 1 entry with pieces == 5.
        for i in 0..5u64 {
            push_cut(Some(0), 0x1000 + i * 256, 256);
        }
        // Standalone cut (`arena: None`) -> never merges.
        push_cut(None, 0x1500, 256);
        // 4 contiguous cuts in arena 1 -> coalesced into 1 entry with pieces == 4.
        for i in 0..4u64 {
            push_cut(Some(1), 0x4000 + i * 512, 512);
        }
        // Non-16-aligned tail merges into the preceding aligned run, while the cut
        // AFTER it (offset padded to 16 bytes) does NOT merge across the 12-byte pad.
        push_cut(Some(1), 0x4800, 20);
        push_cut(Some(1), 0x4814, 64);

        assert_eq!(queued.len(), 4);
        assert_eq!(queued[0].pieces, 5);
        assert_eq!(queued[1].pieces, 1);
        assert_eq!(queued[2].pieces, 5);
        assert_eq!(queued[3].pieces, 1);
        assert_eq!(waiting, [5, 6]);

        let mut taken_per_arena = [0u32; 2];
        let mut taken_none = 0u32;
        take_queued_pieces(
            &queued,
            |e| (e.arena, e.pieces),
            |arena| match arena {
                Some(i) => {
                    assert!(waiting[i] > 0, "Staging::taken underflow on arena {i}");
                    waiting[i] -= 1;
                    taken_per_arena[i] += 1;
                }
                None => taken_none += 1,
            },
        );
        assert_eq!(waiting, [0, 0]);
        assert_eq!(taken_per_arena, cuts_per_arena);
        assert_eq!(taken_none, standalone_cuts);
    }

    #[test]
    fn queued_mirror_concurrent_append_and_drain_never_hides_nonempty_queue() {
        use std::sync::atomic::AtomicUsize;

        // Mirrors the exact `FEED` + `QUEUED` protocol:
        // - Producers hold mutex, either coalesce into `last_mut()` or push and
        //   set `flag.store(true, Release)` only when transitioning empty -> non-empty.
        // - Drainers gate on `flag.load(Acquire)`, take mutex, store `flag.store(false, Release)`,
        //   and drain via `mem::take`.
        struct MockFeed {
            flag: AtomicBool,
            queue: Mutex<Vec<(u64, u64, u32)>>, // (at, len, pieces)
        }

        let feed = Arc::new(MockFeed { flag: AtomicBool::new(false), queue: Mutex::new(Vec::new()) });
        let stop = Arc::new(AtomicBool::new(false));
        let drained_pieces = Arc::new(AtomicUsize::new(0));

        const PRODUCERS: usize = 4;
        const ITEMS_PER_PRODUCER: usize = 4_000;

        let mut consumers = Vec::new();
        for _ in 0..2 {
            let f = Arc::clone(&feed);
            let stop = Arc::clone(&stop);
            let drained = Arc::clone(&drained_pieces);
            consumers.push(std::thread::spawn(move || {
                while !stop.load(Ordering::Acquire) {
                    if f.flag.load(Ordering::Acquire) {
                        let batch = {
                            let mut q = f.queue.lock().unwrap();
                            f.flag.store(false, Ordering::Release);
                            if q.is_empty() {
                                continue;
                            }
                            std::mem::take(&mut *q)
                        };
                        let pieces: usize = batch.iter().map(|&(_, _, p)| p as usize).sum();
                        drained.fetch_add(pieces, Ordering::Relaxed);
                    } else {
                        std::thread::yield_now();
                    }
                }
            }));
        }

        let mut producers = Vec::new();
        for tid in 0..PRODUCERS {
            let f = Arc::clone(&feed);
            producers.push(std::thread::spawn(move || {
                for i in 0..ITEMS_PER_PRODUCER {
                    let mut q = f.queue.lock().unwrap();
                    let at = ((tid * ITEMS_PER_PRODUCER + i) as u64) * 256;
                    // Exercise both the coalescing branch (no flag write) and the empty -> non-empty branch.
                    if let Some(prev) = q.last_mut()
                        && prev.0 + prev.1 == at
                    {
                        prev.1 += 256;
                        prev.2 += 1;
                    } else {
                        let was_empty = q.is_empty();
                        q.push((at, 256, 1));
                        if was_empty {
                            f.flag.store(true, Ordering::Release);
                        }
                    }
                }
            }));
        }

        for p in producers {
            p.join().unwrap();
        }
        stop.store(true, Ordering::Release);
        for c in consumers {
            c.join().unwrap();
        }

        // One final check using ONLY the `QUEUED` mirror: if anything remained in the queue,
        // `flag` MUST be true (never hidden behind `false`).
        if feed.flag.load(Ordering::Acquire) {
            let batch = {
                let mut q = feed.queue.lock().unwrap();
                feed.flag.store(false, Ordering::Release);
                std::mem::take(&mut *q)
            };
            let pieces: usize = batch.iter().map(|&(_, _, p)| p as usize).sum();
            drained_pieces.fetch_add(pieces, Ordering::Relaxed);
        }

        assert!(
            feed.queue.lock().unwrap().is_empty(),
            "non-empty queue was hidden behind QUEUED == false"
        );
        assert!(!feed.flag.load(Ordering::Acquire));
        assert_eq!(drained_pieces.load(Ordering::Relaxed), PRODUCERS * ITEMS_PER_PRODUCER);
    }

    #[test]
    #[ignore = "manual release benchmark"]
    fn benchmark_heapfeed_outside_and_coalesce() {
        use std::hint::black_box;
        use std::time::Instant;

        // 1. outside() on 4 cards_own ranges x 2,000,000 announcements.
        const ANNOUNCE: usize = 2_000_000;
        let skip = [(0x10_0000, 0x20_0000), (0x40_0000, 0x50_0000), (0x80_0000, 0x90_0000), (0xC0_0000, 0xD0_0000)];
        let ranges = [(0x25_0000, 0x25_1000), (0x35_0000, 0x45_0000), (0x01_0000, 0x02_0000), (0xE0_0000, 0xE1_0000)];

        let t0 = Instant::now();
        let mut old_bytes = 0usize;
        for i in 0..ANNOUNCE {
            let (from, to) = ranges[i & 3];
            for (a, b) in old_outside(black_box(from), black_box(to), black_box(&skip)) {
                old_bytes += b - a;
            }
        }
        let old_outside_ms = t0.elapsed().as_secs_f64() * 1000.0;

        let t1 = Instant::now();
        let mut new_bytes = 0usize;
        for i in 0..ANNOUNCE {
            let (from, to) = ranges[i & 3];
            for (a, b) in outside(black_box(from), black_box(to), black_box(&skip)) {
                new_bytes += b - a;
            }
        }
        let new_outside_ms = t1.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(old_bytes, new_bytes);

        println!(
            "heapfeed outside() ({ANNOUNCE} announcements, 4 cards_own ranges): old={old_outside_ms:.2} ms -> new={new_outside_ms:.2} ms ({:.2}x)",
            old_outside_ms / new_outside_ms
        );
    }

    /// A queued copy as the order sees it: its number, where it lands on the
    /// card, and the byte it writes (its step, to tell the writes apart).
    #[derive(Clone, Copy, Debug)]
    struct Card {
        seq: u64,
        at: usize,
        len: usize,
        value: u8,
    }

    fn apply(card: &mut [u8], copies: &[Card]) {
        for c in copies {
            card[c.at..c.at + c.len].fill(c.value);
        }
    }

    /// The feed's queue with the shards' drained into it, as [`take_all`] does.
    fn drained<T, const N: usize>(mut feed: Vec<T>, shards: [Vec<T>; N], seq: impl Fn(&T) -> u64) -> Vec<T> {
        let shards = shards.map(Mutex::new);
        let held = shards.each_ref().map(|m| m.lock().unwrap());
        drain_in_seq(held, true, &mut feed, |_, q, into| into.append(q), seq);
        assert!(shards.iter().all(|m| m.try_lock().is_ok_and(|q| q.is_empty())));
        feed
    }

    /// `CMAC_HEAP_SHORT_LOCKS`: a shard drained is free while the next ones
    /// are drained, and what is queued there meanwhile stays for the next
    /// submission; with the switch off every shard is held to the end.
    #[test]
    fn a_drained_shard_is_free_while_the_others_are_drained() {
        for one_by_one in [true, false] {
            let shards = [vec![1u64, 4], vec![2, 3], vec![5]].map(Mutex::new);
            let held = shards.each_ref().map(|m| m.lock().unwrap());
            let mut into = Vec::new();
            drain_in_seq(
                held,
                one_by_one,
                &mut into,
                |index, q, into| {
                    into.append(q);
                    for (i, shard) in shards.iter().enumerate() {
                        let free = shard.try_lock();
                        assert_eq!(free.is_ok(), one_by_one && i < index, "shard {i} while {index} is drained");
                        if let Ok(mut q) = free {
                            q.push(6 + index as u64);
                        }
                    }
                },
                |&seq| seq,
            );
            assert_eq!(into, [1, 2, 3, 4, 5]);
            let left: Vec<u64> = shards.iter().flat_map(|m| m.lock().unwrap().clone()).collect();
            assert_eq!(left, if one_by_one { vec![7, 8, 8] } else { vec![] });
        }
    }

    /// Copies numbered across the feed and three shards in one fixed
    /// interleaving, with overlapping card ranges: the merged queue gives the
    /// card the bytes of the interleaving applied in order, where the queues
    /// taken one after the other (no merge by number) would not.
    #[test]
    fn copies_from_separate_shards_reach_the_card_in_the_order_they_were_numbered() {
        // (queue: 0 the feed, 1..=3 shards; card offset; length)
        let steps: [(usize, usize, usize); 12] = [
            (1, 0, 32),
            (2, 8, 16),
            (0, 4, 8),
            (3, 0, 4),
            (1, 12, 8),
            (2, 0, 64),
            (3, 30, 10),
            (0, 16, 16),
            (1, 31, 1),
            (3, 2, 4),
            (2, 40, 8),
            (1, 44, 20),
        ];
        let mut queues: [Vec<Card>; 4] = Default::default();
        let mut in_order = Vec::new();
        for (step, &(queue, at, len)) in steps.iter().enumerate() {
            let c = Card { seq: next_seq(), at, len, value: step as u8 + 1 };
            queues[queue].push(c);
            in_order.push(c);
        }

        let mut expected = [0u8; 64];
        apply(&mut expected, &in_order);

        let [feed, a, b, c] = queues;
        let mut unmerged = feed.clone();
        unmerged.extend(a.iter().chain(&b).chain(&c).copied());
        let mut naive = [0u8; 64];
        apply(&mut naive, &unmerged);
        assert_ne!(naive, expected, "the steps must overlap so that the order shows");

        let drained = drained(feed, [a, b, c], |c| c.seq);
        assert_eq!(drained.len(), steps.len());
        assert!(drained.windows(2).all(|w| w[0].seq < w[1].seq));
        let values: Vec<u8> = drained.iter().map(|c| c.value).collect();
        assert_eq!(values, (1..=steps.len() as u8).collect::<Vec<_>>());
        let mut card = [0u8; 64];
        apply(&mut card, &drained);
        assert_eq!(card, expected);
    }

    /// A copy as the merge sees it: its number, where it lands on the card
    /// and its bytes (a merge appends the next copy's bytes).
    #[derive(Clone, Debug)]
    struct Run {
        seq: u64,
        at: usize,
        bytes: Vec<u8>,
    }

    /// Queues `bytes` at `at` into `queue` under `seq` as the feed and the
    /// shards do: merged into the last copy when it touches it and `seq`
    /// directly follows its number.
    fn queue_run(queue: &mut Vec<Run>, seq: u64, at: usize, bytes: &[u8]) -> bool {
        let merged = merge_if_next(queue, seq, |r| r.seq, |prev| {
            if prev.at + prev.bytes.len() == at {
                prev.bytes.extend_from_slice(bytes);
                true
            } else {
                false
            }
        });
        if !merged {
            queue.push(Run { seq, at, bytes: bytes.to_vec() });
        }
        merged
    }

    /// The race in vanya890's review on #3859, in both interleavings and with
    /// no threads: shard 1 holds A; a copy C that touches A and another
    /// shard's copy B over the same card bytes take their numbers in one order
    /// or the other before either is queued. C merges into A only when it was
    /// numbered first, and either way the card ends with the bytes of the copy
    /// numbered last, as if the copies were applied one by one in number order.
    #[test]
    fn a_merge_never_puts_a_copy_ahead_of_one_numbered_before_it() {
        for c_first in [true, false] {
            let mut one = Vec::new();
            let mut two = Vec::new();
            // Numbers as `next_seq` would hand them out, kept local: other tests take
            // from `SEQ` in parallel.
            let a = 0;
            assert!(!queue_run(&mut one, a, 0, &[1; 8]));
            let (c, b) = if c_first { (1, 2) } else { (2, 1) };
            // Both queue only once both numbers are taken, B first: C's thread was the
            // slower to reach its shard's lock.
            assert!(!queue_run(&mut two, b, 8, &[2; 8]));
            assert_eq!(queue_run(&mut one, c, 8, &[3; 8]), c_first, "C merges into A only when numbered next after it");

            let drained = drained(one, [two], |r| r.seq);
            assert!(drained.windows(2).all(|w| w[0].seq < w[1].seq));
            let mut card = [0u8; 16];
            for r in &drained {
                card[r.at..r.at + r.bytes.len()].copy_from_slice(&r.bytes);
            }
            let last = if c_first { 2 } else { 3 };
            assert_eq!(card[..8], [1; 8]);
            assert_eq!(card[8..], [last; 8], "c_first {c_first}: the copy numbered last must win");
        }
    }

    /// Threads numbering their copies under their own shard's lock, as
    /// `written_sharded` does, all to one overlapping range: the merged queue
    /// is in one strictly rising order, keeps each thread's own order, loses
    /// nothing, and leaves on the card the copy numbered last.
    #[test]
    fn copies_numbered_under_shard_locks_on_many_threads_merge_into_one_order() {
        const THREADS: usize = 8;
        const EACH: usize = 2_000;
        let shards: Vec<Mutex<Vec<(Card, usize, usize)>>> = (0..THREADS / 2).map(|_| Mutex::new(Vec::new())).collect();
        std::thread::scope(|s| {
            for t in 0..THREADS {
                let shard = &shards[t % shards.len()];
                s.spawn(move || {
                    for i in 0..EACH {
                        let mut q = shard.lock().unwrap();
                        let c = Card { seq: next_seq(), at: (i % 7) * 2, len: 8, value: (t * 31 + i) as u8 };
                        q.push((c, t, i));
                    }
                });
            }
        });
        let queues: Vec<Vec<(Card, usize, usize)>> = shards.into_iter().map(|m| m.into_inner().unwrap()).collect();
        let [one, two, three, four] = queues.try_into().unwrap();
        let drained = drained(one, [two, three, four], |x| x.0.seq);

        assert_eq!(drained.len(), THREADS * EACH);
        assert!(drained.windows(2).all(|w| w[0].0.seq < w[1].0.seq));
        let mut next = [0usize; THREADS];
        for &(_, t, i) in &drained {
            assert_eq!(i, next[t], "thread {t}'s copies out of its own order");
            next[t] += 1;
        }
        let copies: Vec<Card> = drained.iter().map(|x| x.0).collect();
        let mut card = [0u8; 24];
        apply(&mut card, &copies);
        for (byte, &got) in card.iter().enumerate() {
            let last = copies.iter().filter(|c| (c.at..c.at + c.len).contains(&byte)).max_by_key(|c| c.seq);
            assert_eq!(got, last.map_or(0, |c| c.value), "byte {byte}");
        }
    }

    /// Only the last writer of a count wakes, and only when a submission is registered.
    #[test]
    fn only_the_last_writer_signals_a_registered_waiter() {
        use std::sync::atomic::AtomicUsize;
        let waiters = WriterWaiters(AtomicUsize::new(1));
        let writing = AtomicUsize::new(2);
        waiters.finish(&writing, |_| panic!("another copy is pending"));
        let mut signal = None;
        waiters.finish(&writing, |address| signal = Some(address));
        assert_eq!(signal, Some(writing.as_ptr().cast_const().cast()));

        waiters.0.store(0, Ordering::Relaxed);
        writing.store(1, Ordering::Relaxed);
        waiters.finish(&writing, |_| panic!("no submitter is waiting"));
    }

    /// Blocked submissions go on only once the last writer is done, whatever woke them before.
    #[test]
    fn waiting_submitters_need_the_last_writer_even_after_an_early_wake() {
        use std::sync::atomic::AtomicUsize;
        let waiters = WriterWaiters(AtomicUsize::new(0));
        let writing = AtomicUsize::new(2);
        let copied = AtomicUsize::new(0);
        std::thread::scope(|scope| {
            let submit = || {
                waiters.wait(&writing);
                copied.load(Ordering::Relaxed)
            };
            let first = scope.spawn(submit);
            let second = scope.spawn(submit);
            let start = std::time::Instant::now();
            while waiters.0.load(Ordering::Acquire) != 2 && start.elapsed().as_secs() < 5 {
                std::thread::yield_now();
            }
            let registered = waiters.0.load(Ordering::Acquire);
            copied.store(1, Ordering::Relaxed);
            waiters.finish(&writing, crate::fence::wake_address);
            crate::fence::wake_address(writing.as_ptr().cast());
            std::thread::sleep(std::time::Duration::from_millis(3));
            let remaining = waiters.0.load(Ordering::Acquire);
            copied.store(2, Ordering::Relaxed);
            waiters.finish(&writing, crate::fence::wake_address);
            assert_eq!((registered, remaining), (2, 2));
            assert_eq!(first.join().unwrap(), 2);
            assert_eq!(second.join().unwrap(), 2);
        });
        // The last writer can also finish before the registration.
        waiters.wait(&writing);
        assert_eq!(waiters.0.load(Ordering::Relaxed), 0);
    }

    /// `written_sharded`'s protocol run by threads against a submitter, with plain memory where the
    /// upload buffers are (those need a device): a writer counts itself in the generation under its
    /// shard's lock, queues, and takes the bytes with the lock let go (`Pending::take`); the
    /// submitter takes every queue with all shards held, moving the generation on, then waits in
    /// `writers_done`. Every copy taken must have all of its bytes when `writers_done` returns.
    #[test]
    fn every_copy_taken_has_its_bytes_once_writers_done_returns() {
        const WRITERS: usize = 6;
        const EACH: usize = 400;
        const LEN: usize = 16 * 1024;
        struct Taken {
            dst: usize,
            value: u8,
        }
        let sources: Vec<Vec<u8>> = (0..WRITERS).map(|t| vec![t as u8 + 1; LEN]).collect();
        let mut uploads: Vec<Vec<u8>> = (0..WRITERS * EACH).map(|_| vec![0u8; LEN]).collect();
        let dsts: Vec<usize> = uploads.iter_mut().map(|u| u.as_mut_ptr() as usize).collect();
        let shards: Vec<Mutex<Vec<Taken>>> = (0..WRITERS).map(|_| Mutex::new(Vec::new())).collect();
        let stop = AtomicBool::new(false);
        let mut checked = 0usize;
        std::thread::scope(|s| {
            let writers: Vec<_> = (0..WRITERS)
                .map(|t| {
                    let (shards, sources, dsts) = (&shards, &sources, &dsts);
                    s.spawn(move || {
                        let writing = &SHARD_WRITING[t].0;
                        for i in 0..EACH {
                            let dst = dsts[t * EACH + i];
                            let pending = {
                                let mut q = shards[t].lock().unwrap();
                                let generation = GENERATION.load(Ordering::Relaxed) & 1;
                                writing[generation].fetch_add(1, Ordering::AcqRel);
                                q.push(Taken { dst, value: t as u8 + 1 });
                                Pending { src: sources[t].as_ptr() as usize, dst: dst as *mut u8, len: LEN, writer: &writing[generation] }
                            };
                            pending.take();
                        }
                    })
                })
                .collect();
            let submitter = s.spawn(|| {
                let mut seen = 0usize;
                while !stop.load(Ordering::Acquire) || seen < WRITERS * EACH {
                    let (taken, generation) = {
                        let mut held: Vec<_> = shards.iter().map(|m| m.lock().unwrap()).collect();
                        let generation = next_generation();
                        let taken: Vec<Taken> = held.iter_mut().flat_map(|q| std::mem::take(&mut **q)).collect();
                        (taken, generation)
                    };
                    writers_done(generation);
                    for c in &taken {
                        // SAFETY: an upload of `LEN` bytes, kept for the test.
                        let bytes = unsafe { std::slice::from_raw_parts(c.dst as *const u8, LEN) };
                        assert!(bytes.iter().all(|&b| b == c.value), "a copy taken before its bytes were all written");
                    }
                    seen += taken.len();
                    std::thread::yield_now();
                }
                seen
            });
            for w in writers {
                w.join().unwrap();
            }
            stop.store(true, Ordering::Release);
            checked = submitter.join().unwrap();
        });
        assert_eq!(checked, WRITERS * EACH);
        drop(uploads);
    }

    #[test]
    fn sharded_coalesce_preserves_cross_shard_seq_order_and_cards_own_boundaries() {
        let heap_start = 0x4000_0000usize;
        let mut title_mem = [0xAAu8; 128];
        title_mem[12..20].fill(0x77);
        let cards_own = vec![(heap_start + 40, heap_start + 48)];

        // Two independent shard scratch buffers
        let mut scratches = [Vec::<u8>::new(), Vec::<u8>::new()];
        let mut push = |shard: u8, seq: u64, at: u64, bytes: &[u8]| -> ShardedSmallWrite {
            let buf = &mut scratches[usize::from(shard)];
            let off = buf.len() as u32;
            buf.extend_from_slice(bytes);
            ShardedSmallWrite { at, seq, scratch_off: off, len: bytes.len() as u16, shard }
        };

        // Shard 1 writes [4..12) at seq 20 (LATER than shard 0's seq 10, even though
        // shard 1's scratch_off is 0 and shard 0's scratch_off is 0!)
        let w0 = push(0, 10, 0, &[0x11; 8]);
        let w1 = push(1, 20, 4, &[0x22; 8]);
        // Shard 0 writes [20..28) at seq 25 (bridges [12..20) outside cards_own)
        let w2 = push(0, 25, 20, &[0x33; 8]);
        // Shard 1 writes [14..18) at seq 30 (lands inside gap, must beat gap read!)
        let w3 = push(1, 30, 14, &[0x44; 4]);
        // Shard 0 writes [4..8) AGAIN at seq 35 (later than shard 1's seq 20!)
        let w4 = push(0, 35, 4, &[0x55; 4]);
        // Shard 1 writes [50..58) across cards_own [40..48) -> must split
        let w5 = push(1, 40, 50, &[0x66; 8]);

        let mut writes = vec![w5, w3, w1, w4, w0, w2];
        let mut blocks = Vec::new();
        coalesce_spans_into(&mut writes, heap_start, &cards_own, 64, MAX_SPAN_BYTES, MAX_BRIDGED_GAP_BYTES, &mut blocks);
        assert_eq!(blocks.len(), 2, "cards_own must prevent bridging [28..50)");
        assert_eq!((blocks[0].start, blocks[0].end, blocks[0].has_overlap), (0, 28, true));
        assert_eq!((blocks[1].start, blocks[1].end, blocks[1].has_overlap), (50, 58, false));

        let mut out = Vec::new();
        let group = &mut writes[blocks[0].first..blocks[0].first + blocks[0].count];
        assemble_block_with(
            blocks[0].start,
            blocks[0].end,
            group,
            &mut out,
            |w| {
                let s = &scratches[usize::from(w.shard)];
                &s[w.scratch_off as usize..w.scratch_off as usize + usize::from(w.len)]
            },
            |at, dst| dst.copy_from_slice(&title_mem[at as usize..at as usize + dst.len()]),
        );

        let mut expected = Vec::new();
        expected.extend_from_slice(&[0x11; 4]); // [0..4)  w0 (seq 10)
        expected.extend_from_slice(&[0x55; 4]); // [4..8)  w4 (seq 35) beat w1 (seq 20) & w0 (seq 10)
        expected.extend_from_slice(&[0x22; 4]); // [8..12) w1 (seq 20)
        expected.extend_from_slice(&[0x77; 2]); // [12..14) bridged gap
        expected.extend_from_slice(&[0x44; 4]); // [14..18) w3 (seq 30) beat bridged gap
        expected.extend_from_slice(&[0x77; 2]); // [18..20) bridged gap
        expected.extend_from_slice(&[0x33; 8]); // [20..28) w2 (seq 25)
        assert_eq!(out, expected);
    }

    #[test]
    fn sharded_epoch_partitioning_matches_strict_seq_order_with_interleaved_large_writes() {
        // Simulate interleaved small writes (across 2 shards) and large writes:
        //   seq 10: small [0..16) = 0x11
        //   seq 20: LARGE [8..24) = 0xAA  (overlaps small!)
        //   seq 30: small [16..32) = 0x22 (overlaps LARGE on [16..24)!)
        //   seq 35: small [0..4)   = 0x33 (overlaps earlier small on [0..4))
        //   seq 40: LARGE [40..60) = 0xBB (disjoint from all small writes)
        let mut scratches = [Vec::<u8>::new(), Vec::<u8>::new()];
        let mut push = |shard: u8, seq: u64, at: u64, bytes: &[u8]| -> ShardedSmallWrite {
            let buf = &mut scratches[usize::from(shard)];
            let off = buf.len() as u32;
            buf.extend_from_slice(bytes);
            ShardedSmallWrite { at, seq, scratch_off: off, len: bytes.len() as u16, shard }
        };
        let mut small = [
            push(0, 35, 0, &[0x33; 4]),
            push(1, 30, 16, &[0x22; 16]),
            push(0, 10, 0, &[0x11; 16]),
        ];
        // Large write metadata: (seq, at, len, byte)
        let larges: Vec<(u64, u64, u64, u8)> = vec![(20, 8, 16, 0xAA), (40, 40, 20, 0xBB)];

        // Compute exact reference by replaying every event in strict seq order.
        let mut expected = [0u8; 64];
        expected[0..16].fill(0x11);  // seq 10
        expected[8..24].fill(0xAA);  // seq 20
        expected[16..32].fill(0x22); // seq 30
        expected[0..4].fill(0x33);   // seq 35
        expected[40..60].fill(0xBB); // seq 40

        // Partition small writes around conflicting large seq = 20 (seq 40 does not overlap [0..32))
        let boundaries = [20u64];
        small.sort_unstable_by_key(|w| w.seq);
        let mut emitted: Vec<(u64, u64, Vec<u8>)> = Vec::new();
        for &(seq, at, len, val) in &larges {
            emitted.push((seq, at, vec![val; len as usize]));
        }
        let mut blocks = Vec::new();
        let mut emit_epoch = |slice: &mut [ShardedSmallWrite]| {
            coalesce_spans_into(slice, 0, &[], 0, MAX_SPAN_BYTES, 0, &mut blocks);
            for b in &blocks {
                let group = &mut slice[b.first..b.first + b.count];
                let block_seq = group.iter().map(|w| w.seq).max().unwrap();
                let mut buf = Vec::new();
                assemble_block_with(
                    b.start,
                    b.end,
                    group,
                    &mut buf,
                    |w| {
                        let s = &scratches[usize::from(w.shard)];
                        &s[w.scratch_off as usize..w.scratch_off as usize + usize::from(w.len)]
                    },
                    |_, _| panic!("max_gap=0 must never read gaps"),
                );
                emitted.push((block_seq, b.start, buf));
            }
        };
        let mut cur = 0;
        for &boundary in &boundaries {
            let split = cur + small[cur..].partition_point(|w| w.seq < boundary);
            if split > cur {
                emit_epoch(&mut small[cur..split]);
            }
            cur = split;
        }
        if cur < small.len() {
            emit_epoch(&mut small[cur..]);
        }
        emitted.sort_unstable_by_key(|e| e.0);
        let mut actual = [0u8; 64];
        for (_, at, bytes) in emitted {
            actual[at as usize..at as usize + bytes.len()].copy_from_slice(&bytes);
        }
        assert_eq!(actual, expected);
    }
}

#[cfg(test)]
#[test]
fn merge_if_next_merges_a_run_of_more_than_two() {
    // (first number, pieces), as `Queued` keeps them.
    let mut q = vec![(10u64, 1u32)];
    for seq in 11..15 {
        let merged = merge_if_next(&mut q, seq, |&(s, p)| last_seq(s, p), |prev| {
            prev.1 += 1;
            true
        });
        assert!(merged, "copy {seq} should join the run");
    }
    assert_eq!(q, [(10, 5)]);
    // A number taken elsewhere in between ends the run.
    assert!(!merge_if_next(&mut q, 16, |&(s, p)| last_seq(s, p), |_| true));
}

/// Ours, for the shards' coalescer: the code a submission runs ([`coalesce_into`]) over
/// plain memory, held against every write applied as a copy of its own in number order.
#[cfg(test)]
mod shard_coalesce_tests {
    use super::*;

    /// A copy as the tests make it: its number, where it lands, its bytes.
    struct Sent {
        seq: u64,
        at: u64,
        bytes: Vec<u8>,
    }

    fn span(c: &Sent) -> (u64, u64, u64) {
        (c.seq, c.at, c.bytes.len() as u64)
    }

    /// Numbers without a state of their own to keep (xorshift64*).
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
        }

        fn below(&mut self, n: u64) -> u64 {
            self.next() % n
        }
    }

    /// The card before the submission, and title memory where no write of it
    /// lies: no write holds either byte, so a bridged gap shows.
    const CARD_BEFORE: u8 = 0x00;
    const TITLE_NOW: u8 = 0xEE;

    /// One write of a submission: by a shard into its scratch (`small`) or a
    /// copy of its own.
    struct Write {
        seq: u64,
        at: usize,
        len: usize,
        value: u8,
        small: bool,
    }

    /// Runs `writes` through [`coalesce_into`] as a submission does and
    /// returns the card it leaves, with the copies sent and the gaps read
    /// (card offsets).
    fn run(
        card_len: usize,
        heap_start: usize,
        cards_own: &[(usize, usize)],
        max_gap: u64,
        writes: &[Write],
        shards: usize,
    ) -> (Vec<u8>, usize, Vec<(usize, usize)>) {
        let title = vec![TITLE_NOW; card_len];
        let mut c = Coalesce::default();
        c.scratch_pool.resize_with(shards, Vec::new);
        let mut queued: Vec<Sent> = Vec::new();
        for (i, w) in writes.iter().enumerate() {
            if w.small {
                let shard = i % shards;
                let off = c.scratch_pool[shard].len();
                c.scratch_pool[shard].resize(off + w.len, w.value);
                c.writes.push(ShardedSmallWrite {
                    at: w.at as u64,
                    seq: w.seq,
                    scratch_off: off as u32,
                    len: w.len as u16,
                    shard: shard as u8,
                });
            } else {
                queued.push(Sent { seq: w.seq, at: w.at as u64, bytes: vec![w.value; w.len] });
            }
        }
        // The large copies come merged in number order ([`drain_in_seq`]).
        queued.sort_unstable_by_key(|q| q.seq);
        let mut gaps: Vec<(usize, usize)> = Vec::new();
        coalesce_into(
            &mut c,
            &mut queued,
            span,
            heap_start,
            cards_own,
            max_gap,
            &mut |src, dst, len| {
                let at = src - heap_start;
                gaps.push((at, at + len));
                // SAFETY: `dst` is `len` bytes of a copy made below.
                unsafe { std::ptr::copy_nonoverlapping(title[at..at + len].as_ptr(), dst, len) };
            },
            &mut |seq, at, len| {
                let mut copy = Sent { seq, at, bytes: vec![0xFD; len] };
                let data = copy.bytes.as_mut_ptr();
                Some((copy, data))
            },
        );
        coalesce_done(&mut c);
        let mut card = vec![CARD_BEFORE; card_len];
        for q in &queued {
            card[q.at as usize..q.at as usize + q.bytes.len()].copy_from_slice(&q.bytes);
        }
        (card, queued.len(), gaps)
    }

    /// The card as every write leaves it, each a copy of its own in number
    /// order, and which bytes any write covers.
    fn reference(card_len: usize, writes: &[Write]) -> (Vec<u8>, Vec<bool>) {
        let mut order: Vec<&Write> = writes.iter().collect();
        order.sort_unstable_by_key(|w| w.seq);
        let mut card = vec![CARD_BEFORE; card_len];
        let mut covered = vec![false; card_len];
        for w in order {
            card[w.at..w.at + w.len].fill(w.value);
            covered[w.at..w.at + w.len].fill(true);
        }
        (card, covered)
    }

    /// Holds a run against the reference: a byte some write covers is the
    /// byte of the write numbered last; a byte none covers is as it was, or
    /// title memory where a gap was bridged, and never the latter in the
    /// card's own ranges; and no gap read lies on a byte a write covers.
    /// Returns the copies sent and the gaps read.
    fn check(
        card_len: usize,
        heap_start: usize,
        cards_own: &[(usize, usize)],
        max_gap: u64,
        writes: &[Write],
        shards: usize,
        what: &str,
    ) -> (usize, usize) {
        let (want, covered) = reference(card_len, writes);
        let (got, copies, gaps) = run(card_len, heap_start, cards_own, max_gap, writes, shards);
        let own = |at: usize| cards_own.iter().any(|&(a, b)| (a..b).contains(&(heap_start + at)));
        for at in 0..card_len {
            if covered[at] {
                assert_eq!(got[at], want[at], "{what}: byte {at} is not the write numbered last");
            } else if own(at) {
                assert_eq!(got[at], CARD_BEFORE, "{what}: byte {at} of the card's own was written");
            } else {
                assert!(got[at] == CARD_BEFORE || got[at] == TITLE_NOW, "{what}: byte {at} holds {:#x}", got[at]);
            }
        }
        for &(a, b) in &gaps {
            assert!(max_gap > 0, "{what}: a gap read with no gap allowed");
            assert!((a..b).all(|at| !covered[at] && !own(at)), "{what}: the gap read {a}..{b} lies on a write or the card's own");
        }
        (copies, gaps.len())
    }

    #[test]
    fn coalesced_shard_writes_leave_the_card_as_every_write_in_number_order() {
        let heap_start = 0x4000_0000usize;
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        // What the rounds met, so that the test cannot pass by meeting nothing.
        let (mut gaps_read, mut fewer_copies, mut with_large) = (0usize, 0usize, 0usize);
        for round in 0..600u64 {
            let card_len = 512 + rng.below(3584) as usize;
            let shards = 1 + rng.below(8) as usize;
            // Dense rounds overlap a lot; sparse ones leave gaps to bridge.
            let count = 1 + rng.below(if round % 3 == 0 { 120 } else { 24 }) as usize;
            let large_one_in = [2u64, 5, 20, u64::MAX][rng.below(4) as usize];
            let max_gap = [0u64, 16, 64, 2048][rng.below(4) as usize];
            let mut cards_own: Vec<(usize, usize)> = Vec::new();
            if rng.below(3) != 0 {
                let mut at = rng.below(200) as usize;
                while at + 40 < card_len && cards_own.len() < 3 {
                    let len = 8 + rng.below(32) as usize;
                    cards_own.push((heap_start + at, heap_start + at + len));
                    at += len + 64 + rng.below(1200) as usize;
                }
            }
            let own = |a: usize, b: usize| cards_own.iter().any(|&(x, y)| heap_start + a < y && heap_start + b > x);
            let mut writes: Vec<Write> = Vec::new();
            let mut seq = rng.below(1000);
            for _ in 0..count {
                seq += 1 + rng.below(3);
                let small = large_one_in == u64::MAX || rng.below(large_one_in) != 0;
                let len = if small { 1 + rng.below(96) as usize } else { 1 + rng.below(700) as usize };
                let len = len.min(card_len);
                let at = rng.below((card_len - len + 1) as u64) as usize;
                // An announcement is cut to what lies outside the card's own.
                if own(at, at + len) {
                    continue;
                }
                let value = 1 + (writes.len() % 200) as u8;
                writes.push(Write { seq, at, len, value, small });
            }
            // As the submission: no gap before the card's own ranges are known.
            let max_gap = if cards_own.is_empty() { 0 } else { max_gap };
            let (copies, gaps) = check(card_len, heap_start, &cards_own, max_gap, &writes, shards, &format!("round {round}"));
            gaps_read += gaps;
            fewer_copies += usize::from(copies < writes.len());
            with_large += usize::from(writes.iter().any(|w| !w.small) && writes.iter().any(|w| w.small));
        }
        assert!(gaps_read > 100, "only {gaps_read} gaps were bridged");
        assert!(fewer_copies > 100, "only {fewer_copies} rounds sent fewer copies than writes");
        assert!(with_large > 100, "only {with_large} rounds mixed small writes and large copies");
    }

    /// Own case, through the code a submission runs: small writes around a large copy
    /// that overlaps them, and a large copy apart.
    #[test]
    fn small_writes_around_an_overlapping_large_copy_keep_number_order() {
        let w = |seq, at, len, value, small| Write { seq, at, len, value, small };
        let writes = [
            w(10, 0, 16, 0x11, true),
            w(20, 8, 16, 0xAA, false),
            w(30, 16, 16, 0x22, true),
            w(35, 0, 4, 0x33, true),
            w(40, 40, 20, 0xBB, false),
            // Beside the large copy at 40..60, 4 bytes off: not bridged into it.
            w(41, 64, 8, 0x44, true),
            w(42, 30, 6, 0x55, true),
        ];
        let own = [(0x1000 + 100, 0x1000 + 120)];
        check(128, 0x1000, &own, 2048, &writes, 2, "fixed");
        let (card, _, _) = run(128, 0x1000, &own, 2048, &writes, 2);
        assert_eq!(card[0..4], [0x33; 4]);
        assert_eq!(card[4..8], [0x11; 4]);
        assert_eq!(card[8..16], [0xAA; 8]);
        assert_eq!(card[16..30], [0x22; 14]);
        assert_eq!(card[30..36], [0x55; 6]);
        assert_eq!(card[40..60], [0xBB; 20]);
    }

    /// Nearby small writes with nothing between them become one copy, the gap
    /// read from title memory; a large copy or the card's own between two of
    /// them keeps them apart.
    #[test]
    fn a_gap_is_bridged_only_where_nothing_else_lies() {
        let w = |seq, at, len, value, small| Write { seq, at, len, value, small };
        let own = [(0x2000 + 400, 0x2000 + 410)];
        // Two small writes 32 bytes apart, nothing between: one copy.
        let near = [w(1, 0, 8, 1, true), w(2, 40, 8, 2, true)];
        let (card, copies, gaps) = run(512, 0x2000, &own, 64, &near, 2);
        assert_eq!(copies, 1);
        assert_eq!(gaps, [(8, 40)]);
        assert_eq!(card[8..40], [TITLE_NOW; 32]);
        // A large copy in the gap, numbered before both: the gap stays.
        let large_between = [w(1, 16, 8, 9, false), w(2, 0, 8, 1, true), w(3, 40, 8, 2, true)];
        let (card, copies, gaps) = run(512, 0x2000, &own, 64, &large_between, 2);
        assert_eq!(copies, 3);
        assert!(gaps.is_empty());
        assert_eq!(card[16..24], [9; 8]);
        assert_eq!(card[8..16], [CARD_BEFORE; 8]);
        // The card's own in the gap: the gap stays.
        let own_between = [w(1, 390, 8, 1, true), w(2, 412, 8, 2, true)];
        let (card, copies, gaps) = run(512, 0x2000, &own, 64, &own_between, 2);
        assert_eq!(copies, 2);
        assert!(gaps.is_empty());
        assert_eq!(card[400..410], [CARD_BEFORE; 10]);
        check(512, 0x2000, &own, 64, &large_between, 2, "a large copy between");
    }

    /// A chain of overlapping small writes longer than one copy may be
    /// ([`MAX_SPAN_BYTES`]) is cut into several, and each byte still holds the
    /// write numbered last.
    #[test]
    fn a_chain_longer_than_one_copy_is_cut_and_keeps_number_order() {
        let step = SMALL_MAX - 96;
        let count = MAX_SPAN_BYTES as usize / step + 8;
        let card_len = count * step + SMALL_MAX;
        // Numbered against the order they lie in, so the overlaps show.
        let writes: Vec<Write> = (0..count)
            .map(|i| Write { seq: (count - i) as u64, at: i * step, len: SMALL_MAX, value: 1 + (i % 200) as u8, small: true })
            .collect();
        check(card_len, 0x10_0000, &[], 0, &writes, 3, "chain");
        let (_, copies, _) = run(card_len, 0x10_0000, &[], 0, &writes, 3);
        assert!(copies >= 2, "a chain of {} bytes went up as {copies} copies", count * step);
    }

    /// Small writes that had no upload memory are kept as ranges, each its own bytes and
    /// no bridged gap, and go up with the next submission from title memory as it is
    /// then, numbered after what that submission took; what the card owns by then stays
    /// out. Before, the first copy refused dropped it and every one after it for good
    /// (2026-12-22).
    #[test]
    fn small_writes_with_no_upload_memory_go_up_with_the_next_submission() {
        let (card_len, heap_start) = (512usize, 0x4000usize);
        let title: Vec<u8> = (0..card_len).map(|i| 1 + (i % 250) as u8).collect();
        let mut c = Coalesce::default();
        c.scratch_pool.resize_with(2, Vec::new);
        // Two writes with a gap that is bridged, and one further on.
        for (i, &(seq, at, len)) in [(1u64, 100u64, 20usize), (2, 130, 20), (3, 400, 50)].iter().enumerate() {
            let shard = i % 2;
            let off = c.scratch_pool[shard].len();
            c.scratch_pool[shard].resize(off + len, 0x11);
            c.writes.push(ShardedSmallWrite { at, seq, scratch_off: off as u32, len: len as u16, shard: shard as u8 });
        }
        let mut queued: Vec<Sent> = Vec::new();
        // The first submission: no upload memory.
        coalesce_into(&mut c, &mut queued, span, heap_start, &[], 64, &mut |_, _, _| unreachable!("nothing went up"), &mut |_, _, _| None);
        coalesce_done(&mut c);
        assert!(queued.is_empty());
        c.lost.sort_unstable();
        assert_eq!(c.lost, [(100, 20), (130, 20), (400, 50)]);
        // The next one: the card owns [135, 140) by now, and a shard wrote
        // [405, 410) before the lost ranges are read again.
        let own = [(heap_start + 135, heap_start + 140)];
        c.scratch_pool[0].resize(5, 0x77);
        c.writes.push(ShardedSmallWrite { at: 405, seq: next_seq(), scratch_off: 0, len: 5, shard: 0 });
        c.scratch_pool.resize_with(MAX_SHARDS + 1, Vec::new);
        {
            let Coalesce { lost, scratch_pool, writes, .. } = &mut c;
            retake(lost, heap_start, &own, MAX_SHARDS, &mut scratch_pool[MAX_SHARDS], writes, &mut |src, dst, len| {
                let at = src - heap_start;
                // SAFETY: `dst` is `len` bytes of the scratch.
                unsafe { std::ptr::copy_nonoverlapping(title[at..at + len].as_ptr(), dst, len) };
            });
        }
        assert!(c.lost.is_empty());
        coalesce_into(
            &mut c,
            &mut queued,
            span,
            heap_start,
            &own,
            0,
            &mut |_, _, _| unreachable!("no gap is bridged"),
            &mut |seq, at, len| {
                let mut copy = Sent { seq, at, bytes: vec![0xFD; len] };
                let data = copy.bytes.as_mut_ptr();
                Some((copy, data))
            },
        );
        coalesce_done(&mut c);
        assert!(c.lost.is_empty() && c.scratch_pool[MAX_SHARDS].is_empty());
        let mut card = vec![CARD_BEFORE; card_len];
        for q in &queued {
            card[q.at as usize..q.at as usize + q.bytes.len()].copy_from_slice(&q.bytes);
        }
        assert_eq!(card[100..120], title[100..120]);
        assert_eq!(card[120..130], [CARD_BEFORE; 10], "the gap was no write");
        assert_eq!(card[130..135], title[130..135]);
        assert_eq!(card[135..140], [CARD_BEFORE; 5], "the card's own stays out");
        assert_eq!(card[140..150], title[140..150]);
        assert_eq!(card[400..450], title[400..450], "over the shard's write, numbered before");
        assert!(card[..100].iter().chain(&card[150..400]).chain(&card[450..]).all(|&b| b == CARD_BEFORE));
    }

    /// Refused at submission after submission, small writes are read again as the gate lets
    /// them, not each time; and are on their way with the first that has upload memory. (Every
    /// ask for some is refused here: the memory it has at last is the test's own.)
    #[test]
    fn small_writes_refused_for_long_are_not_read_at_every_submission() {
        const NAME: &str = "heapfeed::shard_coalesce_tests::small_writes_refused_for_long_are_not_read_at_every_submission";
        if crate::pager::alone::run(NAME, &[]) {
            return;
        }
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
        use windows::Win32::Graphics::Direct3D12::*;
        use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter, IDXGIFactory4};
        let _alone = crate::WARP_ALONE.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: plain creations on a device of the test's own, the buffer mapped for good.
        let (buffer, data) = unsafe {
            let adapter = CreateDXGIFactory1::<IDXGIFactory4>().unwrap().EnumWarpAdapter::<IDXGIAdapter>().unwrap();
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_11_0, &mut device).unwrap();
            let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_UPLOAD, ..Default::default() };
            let desc = D3D12_RESOURCE_DESC { Flags: D3D12_RESOURCE_FLAG_NONE, ..crate::poolheap::buffer_desc(1 << 16) };
            let state = D3D12_RESOURCE_STATE_GENERIC_READ;
            let mut made: Option<ID3D12Resource> = None;
            device.unwrap().CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut made).unwrap();
            let (made, mut data) = (made.unwrap(), std::ptr::null_mut());
            made.Map(0, None, Some(&mut data)).unwrap();
            (made, data.cast::<u8>())
        };
        let mut title = vec![0x22u8; 4096];
        let heap_start = title.as_ptr() as usize;
        let mut sc = SubmitCoalescer {
            staging: Staging::new("a test's", uploads_made),
            coalesce: Coalesce::default(),
            cards_own_gen: u64::MAX,
            cards_own: None,
        };
        let mut queued = Vec::new();
        let mut submit = |sc: &mut SubmitCoalescer, write: Option<u64>, mut made: Option<Made>| {
            sc.coalesce.scratch_pool.resize_with(1, Vec::new);
            if let Some(at) = write {
                sc.coalesce.scratch_pool[0].resize(32, 0x11);
                sc.coalesce.writes.push(ShardedSmallWrite { at, seq: next_seq(), scratch_off: 0, len: 32, shard: 0 });
            }
            // (Every snapshot read again has a number of its own.)
            let before = SEQ.load(Ordering::Relaxed);
            crate::cardmem::commit::refusing_all(|| coalesce_shards(sc, &mut queued, heap_start, 1, &mut made));
            coalesce_done(&mut sc.coalesce);
            (SEQ.load(Ordering::Relaxed) - before, std::mem::take(&mut queued))
        };
        // (One is lost in the first submission, another in the third.)
        let mut reads = 0;
        for n in 0..1000 {
            let (read, sent) = submit(&mut sc, [Some(64), None, Some(1024)].get(n).copied().flatten(), None);
            assert!(sent.is_empty());
            reads += read;
        }
        assert!(reads <= 2, "read again {reads} times in 1000 submissions (the pause is a second)");
        let mut lost = sc.coalesce.lost.clone();
        lost.sort_unstable();
        assert_eq!(lost, [(64, 32), (1024, 32)]);
        // The pause is over, and it is refused again: read once, and kept.
        LOST.hurry();
        assert_eq!(submit(&mut sc, None, None).0, 2);
        assert_eq!(submit(&mut sc, None, None).0, 0);
        assert_eq!(sc.coalesce.lost.len(), 2);
        // Another write gets upload memory: that ends the pause for those that wait, and the
        // next submission carries them, as the title's memory is by then.
        let some = || Some(Made::own_buffer(buffer.clone(), data, 1 << 16));
        assert_eq!(submit(&mut sc, Some(2048), some()).1.len(), 1);
        title[64..96].fill(0x33);
        LOST.hurry();
        // (One buffer of its own carries one copy: the other is refused again.)
        let (_, sent) = submit(&mut sc, None, some());
        assert_eq!(sent.len(), 1);
        // SAFETY: the copy's 32 bytes in the mapped buffer.
        let carried = unsafe { std::slice::from_raw_parts(data.add(sent[0].offset as usize), 32) }.to_vec();
        let (went, stayed) = if sent[0].at == 64 { (0x33, 1024) } else { (0x22, 64) };
        assert_eq!((carried, sc.coalesce.lost.clone()), (vec![went; 32], vec![(stayed, 32)]));
        LOST.hurry();
        assert_eq!(submit(&mut sc, None, some()).1.len(), 1);
        assert!(sc.coalesce.lost.is_empty());
        LOST.hurry();
        assert_eq!(LOST.due(), 0, "nothing is lacking");
    }

    /// A range that had no upload memory is announced again when the gate lets it, a piece at a
    /// time, until all of it went up; refused for good it is not asked for at every submission.
    #[test]
    fn a_range_with_no_upload_memory_is_announced_again() {
        if crate::pager::alone::run("heapfeed::shard_coalesce_tests::a_range_with_no_upload_memory_is_announced_again", &[]) {
            return;
        }
        let first = |at: usize, to: usize| (0, Some((at, to)));
        let put = |(_, _): (usize, usize), _: u64, made: &mut Option<()>| if made.is_some() { Put::Done } else { Put::Want(()) };
        // The announcement's own way, refused at its first piece.
        assert!(!super::queued());
        put_outside((0x1000, 0x1000 + 100), first, put, |()| None::<()>);
        assert!(super::queued(), "the next submission looks");
        owe(0x10_0000, 0x10_0000 + REST_MOST as usize + 7);
        for _ in 0..1000 {
            announce_again(|_, _| panic!("asked for in the pause"));
        }
        // Refused again: one try, and the others wait for theirs.
        let asked = std::cell::RefCell::new(Vec::new());
        let refused = |at: usize, len: usize| {
            asked.borrow_mut().push((at, len));
            owe(at, at + len);
        };
        for _ in 0..3 {
            OWED.hurry();
            announce_again(refused);
            announce_again(|_, _| panic!("asked for in a longer pause"));
        }
        let of = |(at, len): (usize, usize)| (at, at + len);
        assert_eq!(asked.borrow().len(), 3);
        assert_eq!(asked.borrow()[0], (0x1000, 100));
        assert_eq!(of(asked.borrow()[1]), (0x10_0000, 0x10_0000 + REST_MOST as usize), "a smaller buffer at a time");
        // There is room: all of it, and once.
        asked.borrow_mut().clear();
        for _ in 0..8 {
            OWED.hurry();
            announce_again(|at, len| asked.borrow_mut().push((at, len)));
        }
        assert_eq!(OWED.due(), 0, "nothing is lacking");
        let mut went: Vec<(u64, u64)> = asked.borrow().iter().map(|&(at, len)| (at as u64, len as u64)).collect();
        assert_eq!(went.iter().map(|&(_, len)| len).sum::<u64>(), 100 + REST_MOST + 7);
        join(&mut went);
        assert_eq!(went, [(0x1000, 100), (0x10_0000, REST_MOST + 7)]);
        assert!(REST.lock().unwrap().is_empty());
    }

    /// Ranges lost more than once are read once, in pieces no longer than a
    /// small write may be, each numbered after the one before.
    #[test]
    fn ranges_lost_twice_are_read_once() {
        let heap_start = 0x8000usize;
        let mut lost = vec![(6000u64, 100u64), (0, 5000), (4000, 2000), (0, 5000), (9000, 10)];
        let (mut scratch, mut writes) = (Vec::new(), Vec::new());
        let mut reads: Vec<(usize, usize)> = Vec::new();
        retake(&mut lost, heap_start, &[], 3, &mut scratch, &mut writes, &mut |src, dst, len| {
            reads.push((src - heap_start, len));
            // SAFETY: `dst` is `len` bytes of the scratch.
            unsafe { std::ptr::write_bytes(dst, 0x5A, len) };
        });
        assert!(lost.is_empty());
        reads.sort_unstable();
        assert_eq!(reads, [(0, SMALL_MAX), (SMALL_MAX, 6100 - SMALL_MAX), (9000, 10)]);
        assert!(scratch.len() == 6110 && scratch.iter().all(|&b| b == 0x5A));
        assert_eq!(writes.len(), 3);
        assert!(writes.iter().all(|w| w.shard == 3 && usize::from(w.len) <= SMALL_MAX));
        assert!(writes.windows(2).all(|p| p[0].seq < p[1].seq));
        let mut held: Vec<(usize, usize)> = writes.iter().map(|w| (w.at as usize, usize::from(w.len))).collect();
        held.sort_unstable();
        assert_eq!(held, reads);
    }

    /// One submission reads at most [`RETAKE_MOST`] bytes again; the rest
    /// stays for the next.
    #[test]
    fn a_long_loss_is_read_over_two_submissions() {
        let mut lost = vec![(100u64, RETAKE_MOST as u64 + 5000)];
        let (mut scratch, mut writes) = (Vec::new(), Vec::new());
        let mut fill = |_: usize, dst: *mut u8, len: usize| {
            // SAFETY: `dst` is `len` bytes of the scratch.
            unsafe { std::ptr::write_bytes(dst, 0x5A, len) }
        };
        retake(&mut lost, 0x1_0000, &[], MAX_SHARDS, &mut scratch, &mut writes, &mut fill);
        assert_eq!(scratch.len(), RETAKE_MOST);
        assert_eq!(writes.len(), RETAKE_MOST / SMALL_MAX);
        assert_eq!(lost, [(100 + RETAKE_MOST as u64, 5000)]);
        // The next submission, the scratch emptied as `coalesce_done` does.
        scratch.clear();
        writes.clear();
        retake(&mut lost, 0x1_0000, &[], MAX_SHARDS, &mut scratch, &mut writes, &mut fill);
        assert!(lost.is_empty());
        assert_eq!(scratch.len(), 5000);
    }

    /// Partition as it stands there: every write held against every large copy, then
    /// against what was moved until nothing moves.
    fn partition_as_vodka(
        larges: &[(u64, u64, u64)],
        writes: &mut Vec<ShardedSmallWrite>,
        overlap_out: &mut Vec<ShardedSmallWrite>,
        conflict_seqs: &mut Vec<u64>,
    ) {
        overlap_out.clear();
        conflict_seqs.clear();
        let mut spans: Vec<(u64, u64)> = Vec::new();
        for &(seq, at, len) in larges {
            let (lo, hi) = (at, at + len);
            if writes.iter().any(|w| w.at < hi && w.at + u64::from(w.len) > lo) {
                conflict_seqs.push(seq);
                spans.push((lo, hi));
            }
        }
        conflict_seqs.sort_unstable();
        conflict_seqs.dedup();
        loop {
            let before = overlap_out.len();
            writes.retain(|w| {
                let end = w.at + u64::from(w.len);
                if spans.iter().any(|&(lo, hi)| w.at < hi && end > lo) {
                    overlap_out.push(*w);
                    spans.push((w.at, end));
                    false
                } else {
                    true
                }
            });
            if overlap_out.len() == before {
                break;
            }
        }
    }

    #[test]
    fn the_sorted_partition_moves_the_writes_vodkas_loop_moves() {
        let mut rng = Rng(0xD1B5_4A32_D192_ED03);
        let (mut moved, mut stayed) = (0usize, 0usize);
        for round in 0..2000 {
            let span = 200 + rng.below(4000);
            let mut seq = 0u64;
            let mut larges: Vec<(u64, u64, u64)> = Vec::new();
            let mut writes: Vec<ShardedSmallWrite> = Vec::new();
            for _ in 0..rng.below(60) {
                seq += 1;
                if rng.below(4) == 0 {
                    let len = 1 + rng.below(300);
                    larges.push((seq, rng.below(span), len));
                } else {
                    let len = 1 + rng.below(80);
                    writes.push(ShardedSmallWrite { at: rng.below(span), seq, scratch_off: 0, len: len as u16, shard: 0 });
                }
            }
            let (mut clean, mut overlap, mut seqs, mut clusters) = (writes.clone(), Vec::new(), Vec::new(), Vec::new());
            let bounds = small_bounds(&writes);
            let sorted =
                partition_overlapping_small_writes(&larges, |&l| l, bounds, &mut clean, &mut clusters, &mut overlap, &mut seqs);
            assert!(!sorted || clean.is_sorted_by_key(|w| (w.at, w.seq)), "round {round}");
            let (mut clean_v, mut overlap_v, mut seqs_v) = (writes.clone(), Vec::new(), Vec::new());
            partition_as_vodka(&larges, &mut clean_v, &mut overlap_v, &mut seqs_v);
            let by_seq = |v: &mut Vec<ShardedSmallWrite>| {
                v.sort_unstable_by_key(|w| w.seq);
                v.iter().map(|w| w.seq).collect::<Vec<_>>()
            };
            assert_eq!(by_seq(&mut clean), by_seq(&mut clean_v), "round {round}: the writes kept");
            assert_eq!(by_seq(&mut overlap), by_seq(&mut overlap_v), "round {round}: the writes moved");
            assert_eq!(seqs, seqs_v, "round {round}: the large copies met");
            moved += overlap.len();
            stayed += clean.len();
        }
        assert!(moved > 1000 && stayed > 1000, "{moved} writes moved, {stayed} stayed");
    }
}
