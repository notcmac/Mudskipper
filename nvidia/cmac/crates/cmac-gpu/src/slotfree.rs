//! The title's view slots go back to its pool only when no list in flight
//! can name them, and their host slots keep what they showed until then.
//!
//! The title gives a view slot back with `desc_view_pool_free`, a lock-free
//! push onto a list that is last in, first out, with no frame count and no
//! fence: the slot freed last is the next one handed out.
//! Two of its paths free a slot
//! while frames in flight still pick it by the index in their data (a
//! material's parameter change, the mip record's release): lists recorded
//! before the free, and for the mip record's release lists of the frame
//! being recorded at the free, recorded after it, carry the index (the same
//! section). On the console that shows nothing: at most one frame is in
//! flight, and a slot handed out again names nothing until its texture's
//! reads are complete, then complete memory. Here the slot's next view is of
//! a host texture whose bytes are copied in at the next submission, and a
//! list sent before reads the texture's piece of the heap as it was left.
//!
//! So the push waits: [`defer`] (from the detour of `desc_view_pool_free`,
//! on the title's thread) queues the slot, and it is pushed ([`send`], and
//! at each later free) when [`FRAMES`] frames have begun since and every
//! submission started by then has finished. The frames counted are the
//! title's submit thread's (`crate::frame::current`: the frame-begin items it
//! has processed), not its render thread's, and a frame's lists are all
//! submitted once the submit thread begins the next frame. While the render
//! thread records frame M, the last frame whose lists can name the slot is
//! M, and the count is M-2 at least: the render thread waits for the present
//! before the last, no more.
//! Once it has recorded M, that last frame is M+1, which the update thread
//! builds then and whose draw data may name the slot, and the count is M-1
//! at least. Either way the count rises by three before every such list is
//! submitted. Until the
//! push no view can be written in the slot: the pool does not have it. The
//! layer's own state is as before: the detour tells it at the title's call
//! that the slot is freed (`crate::descriptor` `view_slot_freeing`,
//! `view_slot_freed`), and its record reads as no view from then
//! ([`defer`] clears the word the push will overwrite with the list's link;
//! no title code reads a freed slot's record).
//!
//! Since 2026-12-22 the wait is longer than the count above, in two ways,
//! both from vodka (skuza-oss/vodka, GPL-3.0-or-later) 8df4d24, adapted there
//! from tequila (recompdev/tequila, GPL-3.0) 49973e7. The frames are one more
//! than the swap chain has buffers, four at least ([`frames_for`]; vodka's
//! reason: the title can still record the freed index into the next frame).
//! And only [`send`] takes a slot's stamp, which names the submission it is
//! about to start (`started + 1`), not the last one started: a free runs on
//! any title thread, where lists handed to `crate::submitahead` may still
//! wait for their numbers, and the slot waits for that next submission even
//! if the card has finished everything started so far. [`defer`] pushes only
//! what an earlier [`send`] stamped. (Unlike vodka, [`LIMIT`] below still
//! pushes early: an empty pool is a crash, a view shown a frame early is not.)
//!
//! The same wait keeps the host slot: a slot freed while it showed a texture
//! of `crate::texevents`' registry keeps showing it while the slot waits here
//! (`crate::texevents::freed_held`), for the lists above, which may run up to
//! the push. Just before the push [`send`] ends that hold, and the host slot
//! is made from its record, null (`crate::texevents::slot_returning`): after
//! the push the pool may give the slot to a view on any thread at once, and
//! that view's making must find the hold over. So no record is ever written
//! in a slot whose hold stands, and one clock, this module's, ends both.
//!
//! The pool has no count of its own and `desc_view_pool_alloc` returns 0
//! from an empty list, untested by its callers. More than [`LIMIT`] slots
//! waiting is taken as a fault of this module's: the oldest are pushed
//! early, their holds ended first all the same, counted and said once.
//!
//! What the push calls is the title's function as it was, which is a
//! compare-and-exchange loop on the pool's globals and may run on any
//! thread.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::{Acquire, Relaxed, Release}};

/// Frames the submit thread must have begun since a free before its stamp
/// is taken, at least (module comment); a run's count is [`frames_for`] its
/// swap chain's buffers. (3 before 2026-12-22.)
const FRAMES: u64 = 4;

/// No submission to wait for is named: [`Queue::take_ready`] stamps nothing.
const NO_FENCE: u64 = 0;

/// The frames to wait with a swap chain of `buffers` back buffers: one more
/// than it has, [`FRAMES`] at least. vodka 8df4d24's `frames_for`.
fn frames_for(buffers: u64) -> u64 {
    buffers.max(FRAMES - 1) + 1
}

/// The swap chain's back buffers as `crate::host` makes it (its `buffers`):
/// Streamline's count where its frame generation owns the swap chain, else
/// what `CMAC_SWAP_BUFFERS` names (2 to 4), else three (the host makes two or
/// three then, and the wait is for three at least). vodka 8df4d24's
/// `swap_buffers`.
pub(crate) fn swap_buffers() -> u64 {
    if crate::slfg::ready() {
        return u64::from(crate::slfg::buffers());
    }
    static ASKED: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *ASKED.get_or_init(|| plain_swap_buffers(std::env::var("CMAC_SWAP_BUFFERS").ok().as_deref()))
}

/// [`swap_buffers`] of what `CMAC_SWAP_BUFFERS` holds, without Streamline.
fn plain_swap_buffers(raw: Option<&str>) -> u64 {
    raw.and_then(|v| v.trim().parse::<u64>().ok()).filter(|n| (2..=4).contains(n)).unwrap_or(3)
}

/// Whether [`send`] may take stamps now: not while calls handed to
/// `crate::submitahead` still wait for their turn, whose lists have no
/// submission number yet. Its worker itself may: the calls before the one it
/// runs have run. vodka 8df4d24's `may_stamp`.
pub(crate) fn may_stamp() -> bool {
    stamp_allowed(crate::submitahead::busy(), crate::submitahead::on_worker)
}

fn stamp_allowed(busy: bool, on_worker: impl FnOnce() -> bool) -> bool {
    !busy || on_worker()
}

/// The stamp [`send`] gives with `started` submissions started: the one it
/// is about to start, or [`NO_FENCE`] where it may take none.
fn fence(started: u64, may_stamp: bool) -> u64 {
    if may_stamp { started.saturating_add(1) } else { NO_FENCE }
}

/// Slots waiting at most. The pool holds 327,680; a driven run frees up to
/// some 2,800 a frame.
const LIMIT: usize = 65_536;
/// Retain at most 32 KiB of ready-slot scratch per thread. Larger bursts are
/// released rather than becoming permanent per-thread memory.
const READY_SCRATCH_CAP: usize = 4_096;

thread_local! {
    static READY_SCRATCH: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) };
}

/// A batch returned by Queue::take_ready. Its bounded thread-local Vec is
/// returned to the scratch slot when the batch has been sent or discarded.
#[derive(Debug)]
struct ReadyBatch(Vec<u64>);

impl ReadyBatch {
    fn take() -> Self {
        Self(READY_SCRATCH.with(|scratch| std::mem::take(&mut *scratch.borrow_mut())))
    }

    fn empty() -> Self {
        Self(Vec::new())
    }

    fn push(&mut self, slot: u64) {
        self.0.push(slot);
    }

    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn len(&self) -> usize {
        self.0.len()
    }

    fn iter(&self) -> std::slice::Iter<'_, u64> {
        self.0.iter()
    }

    #[cfg(test)]
    fn as_slice(&self) -> &[u64] {
        &self.0
    }

    #[cfg(test)]
    fn capacity(&self) -> usize {
        self.0.capacity()
    }

    #[cfg(test)]
    fn discard(mut self) {
        drop(std::mem::take(&mut self.0));
    }
}

impl Drop for ReadyBatch {
    fn drop(&mut self) {
        self.0.clear();
        let capacity = self.0.capacity();
        if capacity == 0 || capacity > READY_SCRATCH_CAP {
            return;
        }
        READY_SCRATCH.with(|scratch| {
            let mut scratch = scratch.borrow_mut();
            if scratch.capacity() < capacity {
                *scratch = std::mem::take(&mut self.0);
            }
        });
    }
}

struct Waiting {
    slot: u64,
    /// The frame of the free.
    frame: u64,
    /// The submission the slot waits for: the one the [`send`] that found
    /// the frames begun since the free was about to start; 0 until then.
    stamp: u64,
}

struct Queue {
    entries: VecDeque<Waiting>,
    /// Length of the stamped prefix `entries[0..stamped]` whose entries all
    /// have `stamp != 0`; every entry at `stamped..` still has `stamp == 0`.
    /// Advancing this cursor avoids rescanning thousands of already-stamped
    /// entries on every `defer` / `send`.
    stamped: usize,
}

impl Queue {
    const fn new() -> Self {
        Self {
            entries: VecDeque::new(),
            stamped: 0,
        }
    }

    fn push(&mut self, slot: u64, frame: u64) {
        self.entries.push_back(Waiting { slot, frame, stamp: 0 });
    }

    /// Stamps newly eligible entries starting at `self.stamped` and drains all
    /// entries whose wait is over (or that exceed `LIMIT`). The frames waited
    /// are [`FRAMES`], the fewest of any run ([`Queue::take_ready_after`]).
    fn take_ready(&mut self, frame: u64, fence: u64, finished: u64) -> (ReadyBatch, u64, u64) {
        self.take_ready_after(FRAMES, frame, fence, finished)
    }

    /// [`Queue::take_ready`] with `wait` frames to wait. An entry whose frames
    /// are over is stamped with `fence`, the submission it waits for; with
    /// [`NO_FENCE`] none is stamped (a free, [`defer`]), and only what an
    /// earlier call stamped can go.
    fn take_ready_after(&mut self, wait: u64, frame: u64, fence: u64, finished: u64) -> (ReadyBatch, u64, u64) {
        if self.entries.is_empty() {
            return (ReadyBatch::empty(), 0, 0);
        }
        // Oldest first, so the frames and the stamps rise along the queue.
        let stamping = fence != NO_FENCE;
        while let Some(w) = self.entries.get_mut(self.stamped).filter(|_| stamping) {
            if frame < w.frame.saturating_add(wait) {
                break;
            }
            w.stamp = fence;
            self.stamped += 1;
        }
        let mut ready = ReadyBatch::take();
        let mut early = 0u64;
        let mut waited_frames = 0u64;
        while let Some(w) = self.entries.front() {
            let over = self.entries.len() > LIMIT;
            if !over && (w.stamp == 0 || finished < w.stamp) {
                break;
            }
            let was_stamped = w.stamp != 0;
            early += u64::from(over && (!was_stamped || finished < w.stamp));
            waited_frames += frame.saturating_sub(w.frame);
            ready.push(w.slot);
            self.entries.pop_front();
            if was_stamped {
                self.stamped -= 1;
            }
        }
        (ready, early, waited_frames)
    }
}

static QUEUE: Mutex<Queue> = Mutex::new(Queue::new());
/// Lock-free mirror of `!QUEUE.entries.is_empty()` so [`send`] skips locking
/// `QUEUE` when idle.
static HAS_WAITING: AtomicBool = AtomicBool::new(false);

/// `desc_view_pool_free` as it was (`apps/cmac` `hooks`), as an address;
/// 0 until the detour is placed.
static PUSH: AtomicUsize = AtomicUsize::new(0);

const DEFERRED: usize = 0;
const PUSHED: usize = 1;
const EARLY: usize = 2;
const WAITED_FRAMES: usize = 3;
/// Host slots made null while their slot waits here: of texture and other
/// views (must be 0: `crate::texevents::freed_held` keeps a registry
/// texture's), of buffer views (the draws' pass over the buffer views picked
/// by index, `crate::draw`, looks at a freed one again and makes it null).
#[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
const NULLED_WAITING: usize = 4;
const COUNTS: usize = 6;
static FRAME: [AtomicU64; COUNTS] = [const { AtomicU64::new(0) }; COUNTS];
static MOST: AtomicU64 = AtomicU64::new(0);
static EARLY_SAID: AtomicU64 = AtomicU64::new(0);
/// The slots given back early since the start, for the session watch's minute
/// (`crate::pager::minute`); must stay 0.
static EARLY_ALL: AtomicU64 = AtomicU64::new(0);

pub(crate) fn early() -> u64 {
    EARLY_ALL.load(Relaxed)
}
/// Diagnostics: the slots in [`QUEUE`], by their record's address, for
/// [`nulled`].
#[cfg(feature = "diagnostics")]
static WAITING: Mutex<Option<std::collections::HashSet<u64>>> = Mutex::new(None);

/// Diagnostics: whether the slot at `slot` (its record's address) waits
/// here for its push.
#[cfg(feature = "diagnostics")]
pub(crate) fn waits(slot: u64) -> bool {
    WAITING.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|w| w.contains(&slot))
}

/// The detour is placed: `push` is `desc_view_pool_free` as it was.
pub fn placed(push: usize) {
    PUSH.store(push, Relaxed);
}

/// The title freed the view slot at `slot` (its record's address), and the
/// layer has been told: the record reads as no view from here on, and the
/// slot goes back to the title's pool when no list in flight can name it
/// (module comment). The slots that can go back now do.
pub fn defer(slot: u64) {
    // A write of the record, counted as the layer's writes are
    // (`crate::descriptor::writing`).
    {
        let _writing = crate::descriptor::writing(slot);
        // SAFETY: the slot's record, which the title gave up with this call
        // and which no thread writes until the pool hands the slot out
        // again; the push writes this word.
        unsafe { (slot as *mut u32).write_unaligned(0) };
    }
    FRAME[DEFERRED].fetch_add(1, Relaxed);
    #[cfg(feature = "diagnostics")]
    WAITING.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default).insert(slot);
    let push = PUSH.load(Relaxed);
    let (ready, early, waited_frames) = {
        let mut q = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
        let frame = crate::frame::current();
        q.push(slot, frame);
        MOST.fetch_max(q.entries.len() as u64, Relaxed);
        let out = if push != 0 {
            // No stamp from a free (module comment, 2026-12-22): what an
            // earlier `send` stamped goes, once its submission has finished.
            q.take_ready(frame, NO_FENCE, crate::host::finished())
        } else {
            (ReadyBatch::empty(), 0, 0)
        };
        HAS_WAITING.store(!q.entries.is_empty(), Release);
        out
    };
    if push != 0 {
        finish_send(push, ready, early, waited_frames);
    }
}

/// Pushes the slots whose wait is over (module comment), each after the
/// layer's hold on its host slot is ended; from [`defer`] and once a
/// submission (`Host::submit`). The holds are ended outside the queue's
/// lock: ending one takes the registry's lock and makes the host slot.
pub(crate) fn send() {
    let push = PUSH.load(Relaxed);
    if push == 0 || !HAS_WAITING.load(Acquire) {
        return;
    }
    let (ready, early, waited_frames) = {
        let mut q = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
        if q.entries.is_empty() {
            HAS_WAITING.store(false, Release);
            return;
        }
        let frame = crate::frame::current();
        // What has finished is read before what has started, so a stamp taken
        // here never reads as finished here; and whether a stamp may be taken
        // before the count it is taken from (vodka 8df4d24: the worker may
        // just have gone idle, and then every number it gave is counted).
        let finished = crate::host::finished();
        let may = may_stamp();
        let out = q.take_ready_after(frames_for(swap_buffers()), frame, fence(crate::host::started(), may), finished);
        if q.entries.is_empty() {
            HAS_WAITING.store(false, Release);
        }
        out
    };
    finish_send(push, ready, early, waited_frames);
}

fn finish_send(push: usize, ready: ReadyBatch, early: u64, waited_frames: u64) {
    if waited_frames > 0 {
        FRAME[WAITED_FRAMES].fetch_add(waited_frames, Relaxed);
    }
    if early > 0 {
        FRAME[EARLY].fetch_add(early, Relaxed);
        EARLY_ALL.fetch_add(early, Relaxed);
        if EARLY_SAID.swap(1, Relaxed) == 0 {
            tracing::warn!(
                "freed view slots: more than {LIMIT} wait to go back to the title's pool; the oldest go back before \
                 their lists have finished (said once; counted in the periodic line)"
            );
        }
    }
    if ready.is_empty() {
        return;
    }
    FRAME[PUSHED].fetch_add(ready.len() as u64, Relaxed);
    #[cfg(feature = "diagnostics")]
    if let Some(w) = WAITING.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        for &slot in ready.iter() {
            w.remove(&slot);
        }
    }
    // SAFETY: `desc_view_pool_free(slot)` as it was, for a slot the title
    // freed and nothing has taken since; a compare-and-exchange loop on the
    // pool's list, on any thread.
    let push: extern "system" fn(u64) -> u64 = unsafe { std::mem::transmute(push) };
    // sc-barriers-11 (`CMAC_AMD_SLOT_BATCH`, an AMD card only; the timer alone with the W0
    // counters): both off, and on every other card, the loop below is the one it was.
    let batch = crate::amd_speed::descriptors::SLOT_BATCH.on();
    if crate::amd_speed::descriptors::slot_batch_timed(batch, crate::amd_speed::w0::on()) {
        let started = std::time::Instant::now();
        let mut skipped = 0u64;
        for &slot in ready.iter() {
            crate::texevents::slot_returning(slot);
            if batch {
                skipped += u64::from(crate::descriptor::view_slot_returning_by_bit(slot));
            } else {
                crate::descriptor::view_slot_returning(slot);
            }
            push(slot);
        }
        crate::amd_speed::descriptors::slot_batch(batch, ready.len() as u64, skipped, started.elapsed());
        return;
    }
    for &slot in ready.iter() {
        // Before the push: once the pool has the slot, a view written there
        // on another thread is made at once and must find no hold.
        crate::texevents::slot_returning(slot);
        crate::descriptor::view_slot_returning(slot);
        push(slot);
    }
}

/// Diagnostics: the host slot of the title slot at `handle` was made null;
/// `buffer`: it held a buffer view. Counted if the slot waits here; of
/// texture and other views, counted by `what` it showed (the texture's
/// description) for the periodic line, and the first [`SAID`] since the
/// start or the title's last frame reset ([`frame_reset`]) said with `how`
/// (who made it null). What it showed, if it was so counted.
#[cfg_attr(not(feature = "diagnostics"), allow(unused_variables))]
pub(crate) fn nulled(handle: u64, buffer: bool, what: impl FnOnce() -> String, how: impl FnOnce() -> String) -> Option<String> {
    #[cfg(feature = "diagnostics")]
    if PUSH.load(Relaxed) != 0
        && WAITING.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|w| w.contains(&handle))
    {
        FRAME[NULLED_WAITING + usize::from(buffer)].fetch_add(1, Relaxed);
        if !buffer {
            let what = what();
            if NULLED_SAID.fetch_add(1, Relaxed) < SAID {
                tracing::trace!(
                    "freed view slots: the host slot of {handle:#x} made null while the slot is held back: it showed \
                     {what}; {} (frame {})",
                    how(),
                    crate::frame::current()
                );
            }
            *NULLED_BY.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default).entry(what.clone()).or_insert(0) += 1;
            return Some(what);
        }
    }
    None
}

/// The title's frame reset begins (`crate::dlss::resetting`): diagnostics
/// builds say the next [`SAID`] nulls of [`nulled`] again, those of what the
/// reset releases.
pub(crate) fn frame_reset() {
    #[cfg(feature = "diagnostics")]
    {
        NULLED_SAID.store(0, Relaxed);
        tracing::debug!("freed view slots: the title's frame reset begins (frame {})", crate::frame::current());
    }
}

/// The nulls [`nulled`] says at most, from the start and from each frame
/// reset.
#[cfg(feature = "diagnostics")]
const SAID: u64 = 200;
#[cfg(feature = "diagnostics")]
static NULLED_SAID: AtomicU64 = AtomicU64::new(0);
/// Since the last line: the nulls [`nulled`] counted of texture and other
/// views, by what the slot showed.
#[cfg(feature = "diagnostics")]
static NULLED_BY: Mutex<Option<std::collections::HashMap<String, u64>>> = Mutex::new(None);

/// The periodic line (diagnostics builds): per frame, the frees held back
/// and the slots pushed, how long they waited, those pushed early for the
/// limit (must be 0), and the host slots made null while they waited
/// ([`nulled`]), then those of texture and other views by what they showed.
pub(crate) fn line(frames: f64) {
    #[cfg(feature = "diagnostics")]
    {
        let c: [f64; COUNTS] = std::array::from_fn(|i| FRAME[i].swap(0, Relaxed) as f64);
        let waiting = QUEUE.lock().unwrap_or_else(|e| e.into_inner()).entries.len();
        if c[DEFERRED] > 0.0 || waiting > 0 {
            tracing::debug!(
                "freed view slots per frame: {:.1} held back from the title's pool, {:.1} given back (after {:.1} frames \
                 on average), {:.2} given back early for the limit of {LIMIT} waiting (expected 0); host slots made \
                 null while their slot was held back: of texture and other views {:.2} (expected 0), of buffer views \
                 {:.2}; now {waiting} wait, the most since the start {}",
                c[DEFERRED] / frames,
                c[PUSHED] / frames,
                if c[PUSHED] > 0.0 { c[WAITED_FRAMES] / c[PUSHED] } else { 0.0 },
                c[EARLY] / frames,
                c[NULLED_WAITING] / frames,
                c[NULLED_WAITING + 1] / frames,
                MOST.load(Relaxed),
            );
        }
        let by = NULLED_BY.lock().unwrap_or_else(|e| e.into_inner()).take().unwrap_or_default();
        if !by.is_empty() {
            let mut by: Vec<(String, u64)> = by.into_iter().collect();
            by.sort_unstable_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            let kinds = by.len();
            let most: Vec<String> = by.iter().take(16).map(|(what, n)| format!("{n} of {what}")).collect();
            tracing::debug!(
                "freed view slots: host slots of texture and other views made null while held back since the last \
                 line, by what they showed ({kinds} kinds, the 16 most): {}",
                most.join("; ")
            );
        }
    }
    #[cfg(not(feature = "diagnostics"))]
    let _ = frames;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clear_ready_scratch() {
        READY_SCRATCH.with(|scratch| drop(std::mem::take(&mut *scratch.borrow_mut())));
    }

    fn ready_scratch_capacity() -> usize {
        READY_SCRATCH.with(|scratch| scratch.borrow().capacity())
    }

    fn ref_take_ready(
        q: &mut VecDeque<Waiting>,
        frame: u64,
        started: u64,
        finished: u64,
    ) -> (Vec<u64>, u64, u64) {
        if q.is_empty() {
            return (Vec::new(), 0, 0);
        }
        for w in q.iter_mut() {
            if w.stamp != 0 {
                continue;
            }
            if frame < w.frame.saturating_add(FRAMES) {
                break;
            }
            w.stamp = started.max(1);
        }
        let mut ready = Vec::new();
        let mut early = 0u64;
        let mut waited_frames = 0u64;
        while let Some(w) = q.front() {
            let over = q.len() > LIMIT;
            if !over && (w.stamp == 0 || finished < w.stamp) {
                break;
            }
            early += u64::from(over && (w.stamp == 0 || finished < w.stamp));
            waited_frames += frame.saturating_sub(w.frame);
            ready.push(w.slot);
            q.pop_front();
        }
        (ready, early, waited_frames)
    }

    #[test]
    fn queue_stamp_cursor_matches_full_scan_and_limit_eviction() {
        let mut fast = Queue::new();
        let mut reference: VecDeque<Waiting> = VecDeque::new();
        let mut slot = 0x1000u64;
        let mut frame = 1u64;
        let mut started = 1u64;
        let mut finished = 0u64;

        let check_invariant = |q: &Queue, r: &VecDeque<Waiting>| {
            assert_eq!(q.entries.len(), r.len());
            assert!(q.stamped <= q.entries.len());
            for (i, (a, b)) in q.entries.iter().zip(r.iter()).enumerate() {
                assert_eq!((a.slot, a.frame, a.stamp), (b.slot, b.frame, b.stamp));
                if i < q.stamped {
                    assert_ne!(a.stamp, 0, "prefix index {i} must be stamped");
                } else {
                    assert_eq!(a.stamp, 0, "suffix index {i} must be unstamped");
                }
            }
        };

        // Steady-state frames with staggered submissions & finishes.
        for step in 0..400u64 {
            if step % 20 == 0 {
                frame += 1;
            }
            if step % 7 == 0 {
                started += 1;
            }
            if step % 11 == 0 && finished < started {
                finished += 1;
            }
            for _ in 0..5 {
                slot += 0x20;
                fast.push(slot, frame);
                reference.push_back(Waiting { slot, frame, stamp: 0 });
                let got = fast.take_ready(frame, started, finished);
                let exp = ref_take_ready(&mut reference, frame, started, finished);
                assert_eq!(got.0.as_slice(), exp.0.as_slice());
                assert_eq!(got.1, exp.1);
                assert_eq!(got.2, exp.2);
                check_invariant(&fast, &reference);
            }
        }

        // Drain everything.
        frame += FRAMES + 1;
        started += 1;
        finished = started;
        let got = fast.take_ready(frame, started, finished);
        let exp = ref_take_ready(&mut reference, frame, started, finished);
        assert_eq!(got.0.as_slice(), exp.0.as_slice());
        assert_eq!(got.1, exp.1);
        assert_eq!(got.2, exp.2);
        assert!(fast.entries.is_empty());
        assert_eq!(fast.stamped, 0);

        // Exceed LIMIT while stamped == 0 (all unstamped -> early eviction must not underflow stamped).
        for _ in 0..=LIMIT + 10 {
            slot += 0x20;
            fast.push(slot, frame);
            reference.push_back(Waiting { slot, frame, stamp: 0 });
        }
        let got = fast.take_ready(frame, started, finished);
        let exp = ref_take_ready(&mut reference, frame, started, finished);
        assert_eq!(got.0.as_slice(), exp.0.as_slice());
        assert_eq!(got.1, exp.1);
        assert_eq!(got.2, exp.2);
        assert_eq!(got.1, 11);
        assert_eq!(fast.stamped, 0);
        check_invariant(&fast, &reference);

        // Exceed LIMIT with a mix of stamped (unfinished) and unstamped entries.
        frame += FRAMES;
        started += 10;
        let got = fast.take_ready(frame, started, finished);
        let exp = ref_take_ready(&mut reference, frame, started, finished);
        assert_eq!(got.0.as_slice(), exp.0.as_slice());
        assert_eq!(got.1, exp.1);
        assert_eq!(got.2, exp.2);
        assert_eq!(fast.stamped, LIMIT);
        for _ in 0..5 {
            slot += 0x20;
            fast.push(slot, frame);
            reference.push_back(Waiting { slot, frame, stamp: 0 });
        }
        let got = fast.take_ready(frame, started, finished);
        let exp = ref_take_ready(&mut reference, frame, started, finished);
        assert_eq!(got.0.as_slice(), exp.0.as_slice());
        assert_eq!(got.1, exp.1);
        assert_eq!(got.2, exp.2);
        assert_eq!(got.1, 5);
        assert_eq!(fast.stamped, LIMIT - 5);
        check_invariant(&fast, &reference);
    }

    /// 2026-12-22, vodka 8df4d24 (after tequila 49973e7): a free takes no
    /// stamp, and the stamp `send` takes names the submission it is about to
    /// start, not the last one started.
    #[test]
    fn only_send_stamps_and_the_stamp_is_the_next_submission() {
        let mut q = Queue::new();
        q.push(0x1000, 10);
        // A free, the frames over and everything ever started finished: no stamp, nothing goes.
        let (ready, early, _) = q.take_ready(10 + FRAMES, NO_FENCE, u64::MAX);
        assert!(ready.is_empty());
        assert_eq!((early, q.stamped, q.entries[0].stamp), (0, 0, 0));
        // `send` one frame short of the wait: no stamp.
        let (ready, _, _) = q.take_ready(10 + FRAMES - 1, fence(7, true), 7);
        assert!(ready.is_empty());
        assert_eq!(q.stamped, 0);
        // `send` with 7 submissions started and all finished: the stamp is 8, which the slot waits for.
        let (ready, _, _) = q.take_ready(10 + FRAMES, fence(7, true), 7);
        assert!(ready.is_empty());
        assert_eq!((q.stamped, q.entries[0].stamp), (1, 8));
        // A free while submission 8 is on the card: the slot still waits.
        let (ready, _, _) = q.take_ready(10 + FRAMES, NO_FENCE, 7);
        assert!(ready.is_empty());
        // Submission 8 has finished: a free pushes it.
        let (ready, early, _) = q.take_ready(10 + FRAMES, NO_FENCE, 8);
        assert_eq!(ready.as_slice(), [0x1000u64].as_slice());
        assert_eq!((early, q.stamped), (0, 0));
        assert!(q.entries.is_empty());
        // A longer wait for a deeper swap chain: `send` stamps at its count of frames, not before.
        q.push(0x2000, 20);
        let (ready, _, _) = q.take_ready_after(frames_for(4), 20 + FRAMES, fence(9, true), 9);
        assert!(ready.is_empty());
        assert_eq!(q.stamped, 0);
        let (ready, _, _) = q.take_ready_after(frames_for(4), 20 + frames_for(4), fence(9, true), 9);
        assert!(ready.is_empty());
        assert_eq!((q.stamped, q.entries[0].stamp), (1, 10));
        // While calls handed ahead still wait for their turn, only their worker stamps.
        assert_eq!(fence(7, false), NO_FENCE);
        assert!(stamp_allowed(false, || unreachable!()));
        assert!(stamp_allowed(true, || true));
        assert!(!stamp_allowed(true, || false));
        // One frame more than the swap chain has buffers, four at least.
        assert_eq!((frames_for(2), frames_for(3), frames_for(4), frames_for(8)), (FRAMES, 4, 5, 9));
        assert_eq!((plain_swap_buffers(None), plain_swap_buffers(Some("4")), plain_swap_buffers(Some("9"))), (3, 4, 3));
    }

    #[test]
    #[ignore = "benchmark"]
    fn benchmark_slotfree_cursor_vs_full_scan() {
        use std::time::Instant;

        // Driven run: ~2,800 frees/frame x 3+ frames queued (~8,400 entries, first 2,800 stamped waiting on GPU finish).
        let mut fast = Queue::new();
        let mut old: VecDeque<Waiting> = VecDeque::new();
        for f in 1..=4u64 {
            for i in 0..2_800u64 {
                let s = (f << 20) + i * 32;
                fast.push(s, f);
                old.push_back(Waiting { slot: s, frame: f, stamp: 0 });
            }
        }
        // Frame 4: frame-1 entries get stamped with stamp=10 (still in flight, finished=9).
        let _ = fast.take_ready(4, 10, 9);
        let _ = ref_take_ready(&mut old, 4, 10, 9);

        let defers = 2_800u64;
        let t0 = Instant::now();
        for i in 0..defers {
            let s = (5u64 << 20) + i * 32;
            old.push_back(Waiting { slot: s, frame: 4, stamp: 0 });
            let (ready, _, _) = ref_take_ready(&mut old, 4, 10, 9);
            std::hint::black_box(ready);
        }
        let old_dt = t0.elapsed();

        let t1 = Instant::now();
        for i in 0..defers {
            let s = (5u64 << 20) + i * 32;
            fast.push(s, 4);
            let (ready, _, _) = fast.take_ready(4, 10, 9);
            std::hint::black_box(ready);
        }
        let new_dt = t1.elapsed();

        eprintln!(
            "{defers} defers in one frame (2,800 stamped + 8,400 queued): old(O(N^2) rescan)={:.3} ms -> new(O(1) cursor)={:.3} ms, speedup={:.1}x",
            old_dt.as_secs_f64() * 1e3,
            new_dt.as_secs_f64() * 1e3,
            old_dt.as_secs_f64() / new_dt.as_secs_f64(),
        );
    }

    #[test]
    fn ready_batch_reuses_bounded_thread_local_scratch() {
        clear_ready_scratch();
        let mut q = Queue::new();
        let mut retained_capacity = 0;
        for batch in 0..4u64 {
            let frame = batch * FRAMES;
            for i in 0..2_800u64 {
                q.push((batch << 20) + i * 32, frame);
            }
            let before = ready_scratch_capacity();
            let (ready, _, _) = q.take_ready(frame + FRAMES, 10, 10);
            assert_eq!(ready.len(), 2_800);
            assert!(ready.capacity() >= 2_800);
            if batch == 0 {
                assert_eq!(before, 0);
                retained_capacity = ready.capacity();
            } else {
                assert_eq!(before, retained_capacity);
                assert_eq!(ready.capacity(), retained_capacity);
            }
            drop(ready);
        }
        assert_eq!(ready_scratch_capacity(), retained_capacity);

        clear_ready_scratch();
        drop(ReadyBatch(Vec::with_capacity(READY_SCRATCH_CAP + 1)));
        assert_eq!(
            ready_scratch_capacity(),
            0,
            "oversized bursts must not be retained"
        );
        clear_ready_scratch();
    }

    #[test]
    #[ignore = "benchmark"]
    fn benchmark_ready_batch_scratch_reuse() {
        use std::time::Instant;

        const BATCHES: u64 = 512;
        const SLOTS: u64 = 2_800;

        fn run(reuse: bool) -> (std::time::Duration, usize, usize) {
            clear_ready_scratch();
            let mut q = Queue::new();
            let mut growths = 0usize;
            let start = Instant::now();
            for batch in 0..BATCHES {
                let frame = batch * FRAMES;
                for i in 0..SLOTS {
                    q.push((batch << 20) + i * 32, frame);
                }
                let before = ready_scratch_capacity();
                let (ready, _, _) = q.take_ready(frame + FRAMES, 10, 10);
                if ready.capacity() > before {
                    growths += 1;
                }
                std::hint::black_box(ready.len());
                if reuse {
                    drop(ready);
                } else {
                    ready.discard();
                }
            }
            let result = (start.elapsed(), growths, ready_scratch_capacity());
            clear_ready_scratch();
            result
        }

        let (fresh, fresh_growths, fresh_retained) = run(false);
        let (reused, reused_growths, reused_retained) = run(true);
        eprintln!(
            "{BATCHES} batches x {SLOTS} slots: fresh capacity-growth batches={fresh_growths}, retained={} B; reused capacity-growth batches={reused_growths}, retained={} B; fresh={:.3} ms, reused={:.3} ms, speedup={:.2}x",
            fresh_retained * std::mem::size_of::<u64>(),
            reused_retained * std::mem::size_of::<u64>(),
            fresh.as_secs_f64() * 1e3,
            reused.as_secs_f64() * 1e3,
            fresh.as_secs_f64() / reused.as_secs_f64(),
        );
    }
}
