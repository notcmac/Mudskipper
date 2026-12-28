//! `CMAC_PRELUDE_UPLOADS`: the uploads ahead of a graphics submission are
//! recorded on the graphics queue, as the first lists of the submission's own
//! `ExecuteCommandLists` call, instead of in a list on the copy queue with a
//! call, a fence signal and a wait of its own.
//!
//! From vodka (skuza-oss/vodka, GPL-3.0-or-later), v0.9.0, 8dfa9ed, 640814a,
//! 93d865d, 6b7af0d and 6ac9aaa, `crates/larp-gpu/src/host.rs`
//! (`UploadPrelude`, `upload_route`, `prelude_takes`, `UploadMark`),
//! 2026-12-22. Vodka has it off; here on by the owner's word of the same day:
//! `1`, the uploads of plain buffers short of [`EARLY_COPY_BYTES`]; `all`, and
//! unset since 2026-12-24, every upload a graphics list can make short of
//! [`BULK_COPY_BYTES`], where the copy queue shares the graphics queue's
//! hardware queue (an NVIDIA card under Windows; `CMAC_COPY_QUEUE_PARALLEL=0|1`
//! says it for another), else as `1`; `0`: none. (`all` flew the same way over
//! the city at 57.1 frames a second instead of 56.3, RTX 5070 Ti, 1440p.)
//!
//! Why: with one hardware queue behind both, a copy list runs behind the
//! graphics work already queued and the submission behind it waits for it.
//! Vodka measured 1.0 to 1.35 ms a frame of the graphics queue standing idle.
//!
//! Ours: the lists are held with the layer's other sends of the submission
//! (`crate::foldsends`, which vodka does not have: `PreludeSends` there), in
//! front of them, so the switch does something only with `CMAC_FOLD_SENDS`
//! and `CMAC_OPT_COPY_BATCH` on, as both are. One drain makes one list: vodka
//! keeps a list open over several drains, this tree has two at most.
//!
//! What holds as on the copy queue:
//! - The copies of one list write disjoint bytes ([`copy_stream::plan`]).
//! - The lists run ahead of every other list of the call: a texture copy or a
//!   card copy that reads one of these buffers sees the uploads, whichever was
//!   recorded first ([`crate::foldsends::hold_first`]).
//! - Compute submissions from here on go behind them (`Host::sends_signal`).
//!
//! What is new:
//! - A destination's first copy promotes it from the common state to the copy
//!   state, where it would stay to the end of the call: each list ends by
//!   moving its destinations back, and the lists behind promote them again.
//! - No buffer is a copy's source and a copy's destination in one call: a
//!   destination that a copy of the drain reads keeps the copy queue. The
//!   sources of today are upload memory and the zeros, which no upload writes.
//! - A buffer the graphics queue wrote so may be written next by the copy
//!   queue, which runs beside it: it waits for the mark behind these lists
//!   first ([`UploadMark`]).

use super::*;
use std::sync::atomic::{AtomicBool, AtomicU64};

/// Which uploads go in the submission's own call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    /// None: every upload goes to the copy queue.
    Off,
    /// Those of plain buffers, not in bulk.
    Plain,
    /// Also those into slabs the CPU maps, tiled buffers and pieces.
    All,
}

fn setting(value: Option<&str>) -> Mode {
    match value.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("0" | "off" | "false" | "no") => Mode::Off,
        Some("1" | "on" | "true" | "yes" | "plain") => Mode::Plain,
        _ => Mode::All,
    }
}

impl Mode {
    /// What is asked for, where the copy queue runs beside the graphics queue
    /// (`parallel`) or not: beside it, the copy queue keeps what it has.
    fn on(self, parallel: bool) -> Self {
        if self == Mode::All && parallel { Mode::Plain } else { self }
    }
}

/// Whether the copy queue runs beside the graphics queue on this card: not on
/// an NVIDIA card under Windows, and so taken for every other card until it is
/// measured there (vodka's `copy_queue_parallel`).
fn parallel(nvidia: bool, wine: bool, asked: Option<&str>) -> bool {
    match asked.map(str::trim) {
        Some("0") => false,
        Some("1") => true,
        _ => !nvidia || wine,
    }
}

/// `CMAC_PRELUDE_UPLOADS`, read once.
pub(super) fn mode(host: &Host) -> Mode {
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| {
        let asked = setting(std::env::var("CMAC_PRELUDE_UPLOADS").ok().as_deref());
        if asked == Mode::Off {
            return asked;
        }
        // SAFETY: a plain query of a live adapter.
        let nvidia = host.adapter.as_ref().and_then(|a| unsafe { a.GetDesc1() }.ok()).is_some_and(|d| d.VendorId == 0x10de);
        let queue = std::env::var("CMAC_COPY_QUEUE_PARALLEL").ok();
        let mode = asked.on(parallel(nvidia, on_wine(), queue.as_deref()));
        tracing::info!(
            ?asked,
            ?mode,
            folded = crate::foldsends::on(),
            batched = crate::perf_flags::opt_copy_batch(),
            "uploads ahead of a submission go in its own call (CMAC_PRELUDE_UPLOADS; needs CMAC_FOLD_SENDS and CMAC_OPT_COPY_BATCH)"
        );
        mode
    })
}

/// A drain of this much or more keeps the copy queue under [`Mode::All`]: a
/// loading screen's or a teleport's, not a frame of play's.
const BULK_COPY_BYTES: u64 = 32 << 20;

/// Whether a drain of `bytes` goes ahead of the lists. `held`: this
/// submission's uploads are there already; the drain may write bytes one of
/// them wrote, and the copy queue would run it first, so it follows them
/// whatever its size.
fn ahead(mode: Mode, bytes: u64, held: bool) -> bool {
    match mode {
        Mode::Off => false,
        Mode::Plain => bytes != 0 && (bytes < EARLY_COPY_BYTES || held),
        Mode::All => bytes != 0 && (bytes < BULK_COPY_BYTES || held),
    }
}

/// Whether a graphics list can take an upload of `class` into a buffer in a
/// heap of type `heap` (`None`: a reserved buffer) and hand it on in the
/// common state.
///
/// A committed or placed buffer in a default heap, and the fed heap in
/// whichever card memory it lies. With [`Mode::All`] also a slab the CPU maps
/// or that lies in a heap of the layer's own kind (both change states as a
/// default heap's buffer does), pieces, and tiled buffers: their mappings go
/// to the graphics queue when they are made and the list runs there later, so
/// the queue itself orders the two. Never upload or readback memory, which
/// keeps one state for good.
fn takes(mode: Mode, class: CopyClass, heap: Option<D3D12_HEAP_TYPE>) -> bool {
    let all = mode == Mode::All;
    if matches!(class, CopyClass::Pieces) && !all {
        return false;
    }
    match heap {
        Some(D3D12_HEAP_TYPE_DEFAULT) => true,
        Some(D3D12_HEAP_TYPE_GPU_UPLOAD) => all || matches!(class, CopyClass::Heap),
        Some(D3D12_HEAP_TYPE_CUSTOM) | None => all,
        Some(_) => false,
    }
}

/// The type of the heap `buffer` lies in; `None` for a reserved buffer, for
/// which the query fails.
fn heap_type(buffer: &ID3D12Resource) -> Option<D3D12_HEAP_TYPE> {
    let mut heap = D3D12_HEAP_PROPERTIES::default();
    // SAFETY: a plain query of a live resource.
    unsafe { buffer.GetHeapProperties(Some(&mut heap), None) }.ok().map(|()| heap.Type)
}

/// Which of a drain's `copies` go ahead of the lists, in their order; empty
/// where none does. By destination, so that the copies of one buffer stay
/// together and in order. `heap_of`: the heap type of a copy's destination,
/// asked once a buffer.
fn split(
    mode: Mode,
    held: bool,
    n: usize,
    copy: impl Fn(usize) -> (CopyClass, usize, usize, u64),
    mut heap_of: impl FnMut(usize) -> Option<D3D12_HEAP_TYPE>,
) -> Vec<bool> {
    if mode == Mode::Off || n == 0 {
        return Vec::new();
    }
    let mut sources: smallvec::SmallVec<[usize; 16]> = smallvec::SmallVec::new();
    for i in 0..n {
        let (_, _, from, _) = copy(i);
        if sources.last() != Some(&from) {
            sources.push(from);
        }
    }
    sources.sort_unstable();
    sources.dedup();
    let mut known: FastMap<usize, bool> = FastMap::default();
    let mut last = (0usize, false);
    let mut bytes = 0u64;
    let taken: Vec<bool> = (0..n)
        .map(|i| {
            let (class, to, _, len) = copy(i);
            if last.0 != to {
                let take = *known
                    .entry(to)
                    .or_insert_with(|| sources.binary_search(&to).is_err() && takes(mode, class, heap_of(i)));
                last = (to, take);
            }
            if last.1 {
                bytes = bytes.saturating_add(len);
            }
            last.1
        })
        .collect();
    if ahead(mode, bytes, held) { taken } else { Vec::new() }
}

/// The graphics fence value behind the uploads sent last in a submission's own
/// call, and the value the copy queue was told to wait for.
struct UploadMark {
    sent: AtomicU64,
    waited: AtomicU64,
}

impl UploadMark {
    const fn new() -> Self {
        Self { sent: AtomicU64::new(0), waited: AtomicU64::new(0) }
    }

    fn sent(&self, value: u64) {
        self.sent.fetch_max(value, Ordering::Release);
    }

    /// Whether a mark was sent that the copy queue was not put behind yet.
    fn unwaited(&self) -> bool {
        self.sent.load(Ordering::Acquire) > self.waited.load(Ordering::Relaxed)
    }

    /// Under the submission lock: `wait` for the mark sent last, unless the
    /// copy queue waits for it already or `completed` has reached it.
    fn wait(&self, completed: impl FnOnce() -> u64, wait: impl FnOnce(u64)) {
        let value = self.sent.load(Ordering::Acquire);
        if value > self.waited.load(Ordering::Relaxed) {
            if completed() < value {
                wait(value);
            }
            self.waited.store(value, Ordering::Relaxed);
        }
    }

    /// [`Self::wait`] for `value`, a mark sent at or before the last
    /// (sc-barriers-04's scoped wait, `CMAC_AMD_UPLOAD_MARK_SCOPED` only).
    /// The marks after it stay unwaited.
    fn wait_upto(&self, value: u64, completed: impl FnOnce() -> u64, wait: impl FnOnce(u64)) {
        let value = value.min(self.sent.load(Ordering::Acquire));
        if value > self.waited.load(Ordering::Relaxed) {
            if completed() < value {
                wait(value);
            }
            self.waited.store(value, Ordering::Relaxed);
        }
    }
}

static MARK: UploadMark = UploadMark::new();

/// Upload lists were held since the last mark ([`marked`]).
static UNMARKED: AtomicBool = AtomicBool::new(false);

/// Since the last frame line: per [`CopyClass`], the copies recorded here and
/// their bytes; then their lists.
static COUNTS: [AtomicU64; 2 * COPY_CLASSES + 1] = [const { AtomicU64::new(0) }; 2 * COPY_CLASSES + 1];

/// The graphics queue's fence was signalled with `value` behind the
/// submission's sends (`Host::sends_at`): the uploads held since the last call
/// are behind it too. Under the submission lock.
pub(super) fn marked(value: u64) {
    if UNMARKED.load(Ordering::Relaxed) {
        UNMARKED.store(false, Ordering::Relaxed);
        MARK.sent(value);
        // (sc-barriers-04: counted with `CMAC_AMD_W0_COUNTERS`, filed with `CMAC_AMD_UPLOAD_MARK_SCOPED`; AMD only.)
        crate::amd_speed::submission::upload_mark::marked(value);
    }
}

/// What the uploads recorded here came to, per frame, for the copy line.
pub(super) fn line(frames: f64) {
    let c: [u64; 2 * COPY_CLASSES + 1] = std::array::from_fn(|i| COUNTS[i].swap(0, Ordering::Relaxed));
    if c.iter().all(|&v| v == 0) {
        return;
    }
    let class = |k: CopyClass| (c[2 * k as usize] as f64 / frames, c[2 * k as usize + 1] as f64 / 1e6 / frames);
    let [h, o, t, w] = [CopyClass::Heap, CopyClass::Object, CopyClass::Taken, CopyClass::Pieces].map(class);
    tracing::info!(
        "uploads in the submissions' own calls per frame: copies (MB) of the fed graphics heap {:.1} ({:.2}), of buffer \
         objects {:.1} ({:.2}), of taken buffers {:.1} ({:.2}), of pieces {:.1} ({:.2}); {:.1} lists",
        h.0,
        h.1,
        o.0,
        o.1,
        t.0,
        t.1,
        w.0,
        w.1,
        c[2 * COPY_CLASSES] as f64 / frames,
    );
}

/// The lists behind may read the buffer's bytes through another buffer placed
/// over the same heap (`crate::shadow::Shadow::on_element`).
pub(super) fn alias_barrier(to: &ID3D12Resource) -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_ALIASING,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Aliasing: std::mem::ManuallyDrop::new(D3D12_RESOURCE_ALIASING_BARRIER {
                // SAFETY: a borrowed pointer, as in `transition`; the barrier never releases it.
                pResourceBefore: unsafe { std::mem::transmute_copy(to) },
                pResourceAfter: std::mem::ManuallyDrop::new(None),
            }),
        },
    }
}

impl Host {
    /// One drain of uploads for submission `number`: those that can go ahead
    /// of its lists in its own call are recorded there, and the rest is given
    /// back for the copy queue, in order. All of them where the switch is off,
    /// the submission holds no sends of its own (the compute queue's, a send
    /// of the layer's), or the drain is bulk. The caller keeps every buffer
    /// until the submission has finished, whichever way it goes. Under the
    /// submission lock.
    pub(super) fn uploads_ahead<'a>(&self, number: u64, copies: Vec<CopyRef<'a>>) -> Vec<CopyRef<'a>> {
        let mode = mode(self);
        if mode == Mode::Off || !crate::foldsends::holding() {
            return copies;
        }
        let taken = split(
            mode,
            // (Also those a send of its own took ahead of the call: no mark
            // is behind them yet for the copy queue to wait for.)
            UNMARKED.load(Ordering::Relaxed),
            copies.len(),
            |i| {
                let c = &copies[i];
                (c.class, c.to.as_raw() as usize, c.from.as_raw() as usize, c.len)
            },
            |i| heap_type(copies[i].to),
        );
        if taken.is_empty() {
            return copies;
        }
        let mut ahead = Vec::with_capacity(copies.len());
        let mut rest = Vec::new();
        for (copy, taken) in copies.into_iter().zip(taken) {
            if taken { ahead.push(copy) } else { rest.push(copy) }
        }
        self.record_ahead(number, &ahead);
        rest
    }

    fn record_ahead(&self, number: u64, copies: &[CopyRef<'_>]) {
        let _zone = cmac_tracy::zone!("prelude uploads");
        let upload = |i: usize| copy_upload(&copies[i]);
        let plan = copy_stream::plan(copies.len(), upload);
        if plan.is_empty() {
            return;
        }
        // The copy queue may have written these buffers before (a slot's
        // clear, a bulk drain): the graphics queue goes behind it, also where
        // the held lists are sent ahead of the submission's call.
        self.behind_copies(crate::queues::GRAPHICS);
        let Some((lease, list)) = self.small_list() else {
            fail(format_args!("no host list for the uploads ahead of a submission's lists"));
        };
        crate::cardzones::layer(&list, true, "layer: uploads ahead of the lists");
        // (destination, a copy of it): a drain names few, in runs.
        let mut written: smallvec::SmallVec<[(usize, usize); 8]> = smallvec::SmallVec::new();
        let mut counts = [0u64; 2 * COPY_CLASSES];
        crate::submitzones::host(|| {
            plan.emit(upload, |i, at, offset, len| {
                let c = &copies[i];
                // SAFETY: the list is open; the caller keeps both buffers
                // until submission `number` has finished.
                unsafe { list.CopyBufferRegion(c.to, at, c.from, offset, len) };
                counts[2 * c.class as usize] += 1;
                counts[2 * c.class as usize + 1] += len;
                let to = c.to.as_raw() as usize;
                if written.last().is_none_or(|&(last, _)| last != to) {
                    written.push((to, i));
                }
            });
            written.sort_unstable();
            written.dedup_by_key(|w| w.0);
            // (sc-barriers-04, `CMAC_AMD_UPLOAD_MARK_SCOPED` on AMD only: the buffers the mark guards.)
            if crate::amd_speed::submission::upload_mark::on() {
                crate::amd_speed::submission::upload_mark::recorded(
                    written.iter().map(|&(to, i)| (to, matches!(copies[i].class, CopyClass::Heap))),
                );
            }
            let mut barriers: smallvec::SmallVec<[D3D12_RESOURCE_BARRIER; 8]> = smallvec::SmallVec::new();
            for &(_, i) in &written {
                let c = &copies[i];
                barriers.push(transition(c.to, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COMMON));
                if matches!(c.class, CopyClass::Heap) {
                    barriers.push(alias_barrier(c.to));
                }
            }
            // SAFETY: live buffers, each promoted to the copy state by the
            // copies above and no further.
            unsafe { list.ResourceBarrier(&barriers) };
        });
        self.hold_uploads(number, (lease, list));
        for (counter, count) in COUNTS.iter().zip(counts) {
            if count != 0 {
                counter.fetch_add(count, Ordering::Relaxed);
            }
        }
        COUNTS[2 * COPY_CLASSES].fetch_add(1, Ordering::Relaxed);
    }

    /// `list`, uploads recorded for submission `number` on this thread and
    /// ended in the common state, is closed and held for its call, ahead of
    /// every other list of it but uploads held before. Compute submissions
    /// from here on and the copy queue go behind it by the mark the
    /// submission's send gives ([`marked`]).
    pub(super) fn hold_uploads(&self, number: u64, (lease, list): Small) {
        crate::cardzones::layer_close(&list);
        crate::cardzones::layer_first(&list);
        // SAFETY: an open list of ours on its own lease, kept below.
        let closed = crate::submitzones::host(|| unsafe { list.Close() }.and_then(|()| list.cast::<ID3D12CommandList>()));
        match closed {
            Ok(closed) => {
                if crate::foldsends::hold_first(closed).is_some() {
                    fail(format_args!("the uploads ahead of a submission's lists have no call to go in"));
                }
            }
            Err(e) => fail(format_args!("the uploads ahead of a submission's lists could not be closed ({e})")),
        }
        keep_small(number, (lease, list), Vec::new());
        // (sc-barriers-04, `CMAC_AMD_UPLOAD_MARK_SCOPED` on AMD only: a hold whose buffers were not told guards all.)
        if crate::amd_speed::submission::upload_mark::on() {
            crate::amd_speed::submission::upload_mark::held();
        }
        self.sends_made.store(true, Ordering::Relaxed);
        UNMARKED.store(true, Ordering::Relaxed);
    }

    /// Before `copies` go to the copy queue: it runs them only once the
    /// graphics queue has run the uploads sent so far in submissions' own
    /// calls, whose buffers they may write ([`UploadMark`]). Pieces only under
    /// [`Mode::All`], where pieces go there too. Nothing with the switch off:
    /// no mark is ever sent. Under the submission lock.
    pub(super) fn copies_behind_uploads(&self, copies: &[CopyRef<'_>]) {
        if !MARK.unwaited()
            || (mode(self) != Mode::All && copies.iter().all(|c| matches!(c.class, CopyClass::Pieces)))
        {
            return;
        }
        use crate::amd_speed::submission::upload_mark::{self, Choice, Outcome};
        let fence = &self.fences[crate::queues::GRAPHICS];
        let mut placed = false;
        let place = |value| {
            placed = true;
            // SAFETY: our queue and fence, at a value whose signal is on
            // the graphics queue.
            if let Err(e) = unsafe { self.copy_queue.Wait(fence, value) } {
                fail(format_args!("the copy queue could not be told to wait for a submission's uploads ({e})"));
            }
        };
        // (sc-barriers-04, `CMAC_AMD_UPLOAD_MARK_SCOPED` on AMD with Plain only: the copy queue
        // waits only for a mark that guards one of the drain's buffers. Off: as before.)
        if upload_mark::on() && mode(self) == Mode::Plain {
            // SAFETY: a plain query of a live fence of ours.
            let done = unsafe { fence.GetCompletedValue() };
            let sent = MARK.sent.load(Ordering::Acquire);
            let drain: smallvec::SmallVec<[upload_mark::Touch; 16]> = copies
                .iter()
                .map(|c| (c.to.as_raw() as usize, c.from.as_raw() as usize, matches!(c.class, CopyClass::Heap)))
                .collect();
            let (upto, older) = match upload_mark::decide(sent, done, &drain) {
                Choice::Skip => {
                    upload_mark::count(Outcome::Skipped, false);
                    return;
                }
                Choice::Full => (sent, false),
                Choice::Upto(value) => (value, true),
            };
            MARK.wait_upto(upto, || done, place);
            upload_mark::waited(upto);
            upload_mark::count(if placed { Outcome::Placed } else { Outcome::Reached }, older);
            return;
        }
        MARK.wait(
            // SAFETY: a plain query of a live fence of ours.
            || unsafe { fence.GetCompletedValue() },
            place,
        );
        // (sc-barriers-04's counter: AMD with `CMAC_AMD_W0_COUNTERS` only, else nothing.)
        upload_mark::count(if placed { Outcome::Placed } else { Outcome::Reached }, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UPLOADS: [CopyClass; 3] = [CopyClass::Heap, CopyClass::Object, CopyClass::Taken];

    #[test]
    fn all_uploads_unless_asked_otherwise_and_only_on_one_hardware_queue() {
        for value in [" 0 ", "off", "FALSE", "no"] {
            assert_eq!(setting(Some(value)), Mode::Off, "{value}");
        }
        for value in ["1", " on ", "TRUE", "yes", "plain"] {
            assert_eq!(setting(Some(value)), Mode::Plain, "{value}");
        }
        for value in [None, Some(""), Some("All")] {
            assert_eq!(setting(value), Mode::All, "{value:?}");
        }
        assert!(!parallel(true, false, None), "an NVIDIA card under Windows");
        assert!(parallel(true, true, None) && parallel(false, false, None));
        assert!(!parallel(false, false, Some("0")) && parallel(true, false, Some("1")));
        assert_eq!(Mode::All.on(true), Mode::Plain);
        assert_eq!(Mode::All.on(false), Mode::All);
        for mode in [Mode::Off, Mode::Plain] {
            assert_eq!((mode.on(true), mode.on(false)), (mode, mode));
        }
    }

    #[test]
    fn a_bulk_drain_keeps_the_copy_queue_unless_uploads_are_held() {
        assert_eq!((EARLY_COPY_BYTES, BULK_COPY_BYTES), (2 << 20, 32 << 20));
        for (mode, bulk) in [(Mode::Plain, EARLY_COPY_BYTES), (Mode::All, BULK_COPY_BYTES)] {
            assert!(ahead(mode, 1, false) && ahead(mode, bulk - 1, false));
            assert!(!ahead(mode, bulk, false) && !ahead(mode, u64::MAX, false));
            assert!(ahead(mode, bulk, true), "the copy queue would run it ahead of the older bytes");
            assert!(!ahead(mode, 0, true));
        }
        assert!(!ahead(Mode::Off, 1, false) && !ahead(Mode::Off, 1, true));
    }

    #[test]
    fn only_buffers_that_change_states_on_a_graphics_list_are_taken() {
        for class in UPLOADS {
            assert!(takes(Mode::Plain, class, Some(D3D12_HEAP_TYPE_DEFAULT)));
            assert!(!takes(Mode::Plain, class, None), "a tiled buffer");
            assert!(!takes(Mode::Plain, class, Some(D3D12_HEAP_TYPE_CUSTOM)));
            for heap in [None, Some(D3D12_HEAP_TYPE_DEFAULT), Some(D3D12_HEAP_TYPE_GPU_UPLOAD), Some(D3D12_HEAP_TYPE_CUSTOM)] {
                assert!(takes(Mode::All, class, heap), "{heap:?}");
            }
            for heap in [D3D12_HEAP_TYPE_UPLOAD, D3D12_HEAP_TYPE_READBACK] {
                assert!(!takes(Mode::Plain, class, Some(heap)) && !takes(Mode::All, class, Some(heap)));
            }
        }
        assert!(takes(Mode::Plain, CopyClass::Heap, Some(D3D12_HEAP_TYPE_GPU_UPLOAD)), "the fed heap in either memory");
        assert!(!takes(Mode::Plain, CopyClass::Object, Some(D3D12_HEAP_TYPE_GPU_UPLOAD)), "a slab's slice");
        assert!(!takes(Mode::Plain, CopyClass::Pieces, Some(D3D12_HEAP_TYPE_DEFAULT)));
        assert!(takes(Mode::All, CopyClass::Pieces, None));
    }

    #[test]
    fn a_drain_is_split_by_destination_and_asks_each_buffer_once() {
        // (class, to, from, bytes); buffer 3 is tiled, buffer 9 is read and written.
        let copies = [
            (CopyClass::Object, 1, 100, 16),
            (CopyClass::Object, 3, 100, 16),
            (CopyClass::Taken, 1, 101, 8),
            (CopyClass::Object, 9, 100, 8),
            (CopyClass::Object, 2, 9, 8),
            (CopyClass::Object, 3, 100, 4),
        ];
        let mut asked = Vec::new();
        let taken = split(
            Mode::Plain,
            false,
            copies.len(),
            |i| copies[i],
            |i| {
                asked.push(copies[i].1);
                (copies[i].1 != 3).then_some(D3D12_HEAP_TYPE_DEFAULT)
            },
        );
        assert_eq!(taken, [true, false, true, false, true, false]);
        assert_eq!(asked, [1, 3, 2]);
        // Bulk: all of it stays with the copy queue, unless uploads are held.
        let bulk = [(CopyClass::Heap, 1, 100, 2 << 20)];
        let plain = |held| split(Mode::Plain, held, 1, |i| bulk[i], |_| Some(D3D12_HEAP_TYPE_DEFAULT));
        assert!(plain(false).is_empty());
        assert_eq!(plain(true), [true]);
        assert!(split(Mode::Off, true, 1, |i| bulk[i], |_| panic!("off")).is_empty());
    }

    #[test]
    fn the_copy_queue_waits_once_for_an_unfinished_upload_mark() {
        let mark = UploadMark::new();
        let mut waits = Vec::new();
        assert!(!mark.unwaited());
        mark.wait(|| panic!("no uploads were sent"), |v| waits.push(v));
        mark.sent(7);
        assert!(mark.unwaited());
        mark.wait(|| 6, |v| waits.push(v));
        assert!(!mark.unwaited());
        mark.wait(|| panic!("already behind it"), |v| waits.push(v));
        // An older mark does not move it back.
        mark.sent(5);
        assert!(!mark.unwaited());
        // One the graphics queue has reached needs no wait.
        mark.sent(9);
        mark.wait(|| 9, |v| waits.push(v));
        assert!(!mark.unwaited());
        assert_eq!(waits, [7]);
    }

    /// sc-barriers-04: the scoped wait for an older mark leaves the newer ones unwaited; never
    /// past the last sent. Off and on NVIDIA the scope is not used at all.
    #[test]
    fn the_scoped_wait_is_for_an_older_mark_and_only_on_amd() {
        crate::amd_speed::test_card(false, || assert!(!crate::amd_speed::submission::upload_mark::on()));
        let mark = UploadMark::new();
        let mut waits = Vec::new();
        mark.sent(9);
        mark.wait_upto(7, || 0, |v| waits.push(v));
        assert!(mark.unwaited(), "mark 9 is still ahead");
        mark.wait_upto(5, || panic!("already behind it"), |v| waits.push(v));
        mark.wait_upto(12, || 0, |v| waits.push(v));
        assert!(!mark.unwaited());
        assert_eq!(waits, [7, 9]);
    }
}
