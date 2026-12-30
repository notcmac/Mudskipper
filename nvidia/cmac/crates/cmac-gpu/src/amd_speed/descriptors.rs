//! The AMD speed plan's `descriptors` lane:
//! its black-box codes 841-848 (`mudskipper_blackbox::schema::reserved_events`), recorded through
//! [`super::event`]; its switches through [`super::switch`] or [`super::Switch`], its counters behind
//! [`super::w0::on`].
//!
//! Codes used so far:
//! - 841 `amd.fill_sample_off` (sc-diagnostics-04): the frame heaps' 1-in-64 fill sample is off.
//!   aux = 0; p = [frame-heap fills held for a close and not counted (total), lists that held
//!   them (total), 0, 0]. Recorded at the first list and then at each power of two of the fills.
//! - 842 `amd.released_sweep` (sc-streaming-21): one heap's sparse pass over released targets.
//!   aux = 0; p = [slots asked under their lock, slots skipped by their bit, microseconds, slots
//!   made null]. Recorded every pass (every 2 s at most, once a heap); logged at powers of two.
//! - 843 `amd.slot_batch` (sc-barriers-11): one timed give-back of freed view slots to the
//!   title's pool. aux = 1 with `CMAC_AMD_SLOT_BATCH` on, 0 for the timer alone (W0 counters);
//!   p = [slots given back, locked looks skipped by the bit, nanoseconds, give-backs so far].
//!   Recorded each timed give-back; logged at powers of two.
//! - 844 `amd.watch_view` (sc-streaming-12): one second of view refreshes guarded with the
//!   write-watch journal unlocked. aux = 0; p = [view refreshes, microseconds waited for the
//!   journal's write lock, microseconds of guarding no longer under it, pages guarded]. Recorded
//!   once a second at most while refreshes come; logged at powers of two of those seconds.
//! - 845 `amd.wc_heap` (sc-streaming-10): one second of the warm write-combined heap. aux = 0;
//!   p = [commits | allocations already committed << 32 (`pack_u32x2`), commit µs | decommit µs
//!   << 32, decommits, warm bytes]. Recorded once a second at most while the title allocates
//!   from or frees to the heap; logged at powers of two of those seconds.
//! - 846 `amd.setter_stripes` (sc-memory-10, [`setters`]): one second of the app's material
//!   setter registry. aux = 1 with `CMAC_AMD_SETTER_STRIPES` on, 0 for the counters alone (W0);
//!   p = [material sets, contended registry lock takes, binds that waited for their material's
//!   setter, flips]. Recorded once a second at most while flips come; logged at powers of two.
//! - 847 `amd.views_lock` (sc-streaming-09, [`views_lock`]): one second of the views' table lock.
//!   aux = 1 with `CMAC_AMD_VIEWS_LOCKFREE` on, 0 for the metric alone (W0); p = [lock takes |
//!   contended takes << 32, wait p99 ns | wait p99.9 ns << 32 (`pack_u32x2`), wait µs in all,
//!   longest `forget` hold ns]. Recorded once a second at most while the lock is taken; logged
//!   ("VIEWS lock: wait µs p99, forget hold max") at powers of two of those seconds.
//! - 848 `amd.views_lockfree` (sc-streaming-09): the same second's lock-free reads, with
//!   `CMAC_AMD_VIEWS_LOCKFREE` on only. aux = 0; p = [reads answered by the copy (a view), of
//!   them no view (generation moved), reads sent to the lock, entries copied].

pub mod setters;
pub mod views_lock;

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// sc-diagnostics-04's black-box code: `amd.fill_sample_off`.
pub const FILL_SAMPLE_OFF_CODE: u16 = 841;

/// sc-diagnostics-04 (2026-12-26): `CMAC_AMD_FILL_SAMPLE_OFF` on an AMD card turns off the frame
/// heaps' 1-in-64 fill sample of `crate::fillclose` (the shared `FRAME_FILLS` add on every held
/// frame-heap fill, the copy at the close, the compare at the submission). The sample is a
/// read-only copy whose only result is a log line, so the picture does not change. Off by
/// default and on every other card: the sample runs as before. Unset it to turn the check back
/// on for a soak run; its counters are kept.
pub static FILL_SAMPLE_OFF: super::Switch = super::Switch::new("CMAC_AMD_FILL_SAMPLE_OFF");

/// Whether this held frame-heap fill is sampled: with the sample on (`off` false) one in
/// `one_in` of them, counted on `fills`, exactly as `crate::fillclose` did before the switch;
/// with it off, none, and `fills` is not touched. (For the tests: `crate::fillclose` has it in place.)
#[cfg(test)]
pub(crate) fn sample_this(off: bool, fills: &AtomicU64, one_in: u64) -> bool {
    !off && fills.fetch_add(1, Relaxed).is_multiple_of(one_in)
}

/// With the sample off: frame-heap fills held for a close and not counted, and the lists that
/// held them. Added once a list (at its fills' run), not once a fill.
static UNCOUNTED: AtomicU64 = AtomicU64::new(0);
static LISTS: AtomicU64 = AtomicU64::new(0);

/// Whether a running total that went from `was` to `now` passed a power of two (or is the first).
fn passed_power_of_two(was: u64, now: u64) -> bool {
    now > was && (was == 0 || (was + 1..=now).any(u64::is_power_of_two))
}

/// With [`FILL_SAMPLE_OFF`] on, at a list's fills' run: its `n` frame-heap fills that were not
/// counted. Says so in the log and the black box at the first list and at each power of two of
/// the total ("frame fills sampling: off (fills F not counted)"). Nothing when `n` is 0.
pub(crate) fn fills_not_counted(n: u64) {
    if n == 0 {
        return;
    }
    let was = UNCOUNTED.fetch_add(n, Relaxed);
    let lists = LISTS.fetch_add(1, Relaxed) + 1;
    let now = was + n;
    if passed_power_of_two(was, now) {
        tracing::info!(
            fills = now,
            lists,
            "frame fills sampling: off (fills {now} not counted; CMAC_AMD_FILL_SAMPLE_OFF, said at powers of two)"
        );
        super::event(FILL_SAMPLE_OFF_CODE, 0, [now, lists, 0, 0]);
    }
}

/// sc-streaming-21's black-box code: `amd.released_sweep`.
pub const RELEASED_SWEEP_CODE: u16 = 842;

/// sc-streaming-21 (2026-12-26): `CMAC_AMD_SPARSE_SWEEP` on an AMD card makes the pass over
/// released render targets (`crate::descriptor::host::HostHeap::unmake_released`, on the
/// released-slots thread every 2 s at most) skip, with no lock, every title slot whose bit says it
/// keeps nothing, as `CMAC_REV5=sweep` does; the full pass takes each slot's lock to find that
/// out. A slot with nothing kept shows no released target, so the same slots are made null (unit
/// test `the_sparse_sweep_meets_the_slots_the_full_sweep_meets`) and the picture does not change.
/// Off by default and on every other card: the full pass, as before.
pub static SPARSE_SWEEP: super::Switch = super::Switch::new("CMAC_AMD_SPARSE_SWEEP");

/// What one heap's pass over released targets asked: slots asked under their lock, and slots
/// skipped by their bit with no lock.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SweepAsked {
    pub locked: u64,
    pub skipped: u64,
}

/// With [`SPARSE_SWEEP`] on: heaps' passes over released targets so far.
static SWEEPS: AtomicU64 = AtomicU64::new(0);

/// With [`SPARSE_SWEEP`] on, after one heap's pass over released targets: what it asked, how many
/// slots it made null, how long it took. A black-box event each pass (code 842
/// `amd.released_sweep`, p = [slots locked, slots skipped, microseconds, slots made null]), and
/// the log line "released sweep: slots locked N, skipped M, T ms" at the first pass and at each
/// power of two of the passes.
pub(crate) fn released_sweep(asked: SweepAsked, nulled: u32, took: std::time::Duration) {
    let passes = SWEEPS.fetch_add(1, Relaxed) + 1;
    let micros = took.as_micros().min(u128::from(u64::MAX)) as u64;
    super::event(RELEASED_SWEEP_CODE, 0, [asked.locked, asked.skipped, micros, u64::from(nulled)]);
    if passes.is_power_of_two() {
        let ms = micros as f64 / 1000.0;
        tracing::info!(
            locked = asked.locked,
            skipped = asked.skipped,
            nulled,
            passes,
            "released sweep: slots locked {}, skipped {}, {ms:.3} ms (CMAC_AMD_SPARSE_SWEEP, said at powers of two)",
            asked.locked,
            asked.skipped
        );
    }
}

/// sc-barriers-11's black-box code: `amd.slot_batch`.
pub const SLOT_BATCH_CODE: u16 = 843;

/// sc-barriers-11 (2026-12-26): `CMAC_AMD_SLOT_BATCH` (an AMD default) makes the give-back of freed
/// view slots to the title's pool (`crate::slotfree` `finish_send`) ask each slot's "keeps a host
/// resource" by its bit, with no lock, and take the slot's lock only for a slot whose bit is set
/// ([`returning_look`]). `crate::texevents::slot_returning` runs just before on the same thread
/// and, for a slot it held, makes it null and lets its resource go, so the old locked look then
/// finds nothing (the duplicate null mirror the plan row names is already never made [read in
/// code]; what is left of it is this lock). The bit is written under the same lock the old look
/// takes, so a slot is made null exactly where it was (unit test
/// `the_bit_look_mirrors_the_slots_the_locked_look_mirrors`) and the picture does not change.
/// Off (`=0`, or another card with no trial typed): every slot is asked under its lock, as before.
pub static SLOT_BATCH: super::Switch = super::Switch::new("CMAC_AMD_SLOT_BATCH");

/// What the give-back did with one slot's host slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Returning {
    /// It keeps a host resource: made from its record (null), as before.
    Mirror,
    /// It keeps nothing, found under its lock (the old look).
    Nothing,
    /// It keeps nothing, found by its bit with no lock ([`SLOT_BATCH`] on).
    SkippedByBit,
}

/// The look `crate::descriptor` makes at a returning slot: with `batch` off, `keeps_locked`
/// alone, exactly as before (the bit is not read); with it on, the bit first, and the lock only
/// for a slot whose bit says it keeps something.
#[inline]
pub(crate) fn returning_look(
    batch: bool,
    keeps_bit: impl FnOnce() -> bool,
    keeps_locked: impl FnOnce() -> bool,
) -> Returning {
    if batch && !keeps_bit() {
        Returning::SkippedByBit
    } else if keeps_locked() {
        Returning::Mirror
    } else {
        Returning::Nothing
    }
}

/// Whether `finish_send` times its give-back: [`SLOT_BATCH`] on, or the W0 counters on (the
/// timer alone, the old look: the baseline the switch is judged against). Both off, and on every
/// other card: false, and nothing is timed or counted.
#[inline]
pub(crate) fn slot_batch_timed(batch: bool, w0: bool) -> bool {
    batch || w0
}

/// Timed give-backs so far, for the log line's powers of two.
static BATCHES: AtomicU64 = AtomicU64::new(0);
static FREES: AtomicU64 = AtomicU64::new(0);
static SKIPPED: AtomicU64 = AtomicU64::new(0);
static MICROS: AtomicU64 = AtomicU64::new(0);

/// After one timed give-back of `frees` freed view slots (`crate::slotfree` `finish_send`), of
/// which `skipped` were found keeping nothing by their bit, in `took`. A black-box event each
/// give-back (code 843 `amd.slot_batch`, aux = 1 with [`SLOT_BATCH`] on, 0 for the timer alone;
/// p = [slots given back, locked looks skipped, nanoseconds, give-backs so far]), and the log line
/// "slot frees N, duplicate mirrors skipped M, finish_send T µs" (totals) at the first give-back
/// and at each power of two of them.
pub(crate) fn slot_batch(batch: bool, frees: u64, skipped: u64, took: std::time::Duration) {
    let nanos = took.as_nanos().min(u128::from(u64::MAX)) as u64;
    let batches = BATCHES.fetch_add(1, Relaxed) + 1;
    let all_frees = FREES.fetch_add(frees, Relaxed) + frees;
    let all_skipped = SKIPPED.fetch_add(skipped, Relaxed) + skipped;
    let all_micros = MICROS.fetch_add(nanos / 1000, Relaxed) + nanos / 1000;
    super::event(SLOT_BATCH_CODE, u16::from(batch), [frees, skipped, nanos, batches]);
    if batches.is_power_of_two() {
        tracing::info!(
            frees = all_frees,
            skipped = all_skipped,
            micros = all_micros,
            batches,
            batch,
            "slot frees {all_frees}, duplicate mirrors skipped {all_skipped}, finish_send {all_micros} µs \
             (in {batches} give-backs; CMAC_AMD_SLOT_BATCH {}, said at powers of two)",
            if batch { "on" } else { "off, timer only" }
        );
    }
}

/// sc-streaming-12's black-box code: `amd.watch_view`.
pub const WATCH_VIEW_CODE: u16 = 844;

/// sc-streaming-12 (2026-12-26): `CMAC_AMD_WATCH_VIEW_UNLOCKED` on an AMD card makes a refresh of
/// view memory (`crate::watch` `writes_into`, a range whose first block is a known view) guard it
/// before taking the write-watch journal's write lock, and take the lock only to number the
/// asking, note the pages and read them back (`crate::watch` `writes_view_unlocked`). Before, the
/// guarding (protection changes and queries) ran under that lock, and every other refresh, ask
/// ahead and pruning waited behind it.
///
/// The plan row called the move "conservative" as it stood; it is not [read in code]: a second
/// refresh of the same blocks that guards after the first (and so finds them clean) but takes the
/// journal first would not see the first one's pages and would skip a copy once. So the pages a
/// guarding took are held ([`hold_pending`]) until they are in the journal
/// ([`release_pending`]), and every guarding in that time reports them written too
/// ([`pending_into`]): a page is only ever reported written more often, never less (unit test
/// `an_unlocked_guarding_never_hides_a_write`). Lock order is unchanged: the guards' lock and the
/// journal's are never held together on this path. Off by default and on every other card: the
/// guarding stays under the journal's lock and no page is ever held, as before.
pub static WATCH_VIEW_UNLOCKED: super::Switch = super::Switch::new("CMAC_AMD_WATCH_VIEW_UNLOCKED");

/// Adds to `written` (a guarding's pages of `[first, last)`, in order) the pages in `pending`
/// there, kept in order without repeats. With `pending` empty (the switch off, always),
/// `written` is left exactly as it was.
pub(crate) fn pending_into(pending: &BTreeMap<usize, u32>, first: usize, last: usize, written: &mut Vec<usize>) {
    if pending.is_empty() || first >= last {
        return;
    }
    let before = written.len();
    written.extend(pending.range(first..last).map(|(&p, _)| p));
    if written.len() != before {
        written.sort_unstable();
        written.dedup();
    }
}

/// Holds `pages` in `pending` until [`release_pending`] with the same pages.
pub(crate) fn hold_pending(pending: &mut BTreeMap<usize, u32>, pages: &[usize]) {
    for &p in pages {
        *pending.entry(p).or_insert(0) += 1;
    }
}

/// Lets go of `pages` held by [`hold_pending`]; a page another holder still holds stays.
pub(crate) fn release_pending(pending: &mut BTreeMap<usize, u32>, pages: &[usize]) {
    for p in pages {
        if let std::collections::btree_map::Entry::Occupied(mut e) = pending.entry(*p) {
            if *e.get() <= 1 {
                e.remove();
            } else {
                *e.get_mut() -= 1;
            }
        }
    }
}

/// The current second's view refreshes with the journal unlocked.
static VIEW_REFRESHES: AtomicU64 = AtomicU64::new(0);
static VIEW_WAIT_NS: AtomicU64 = AtomicU64::new(0);
static VIEW_GUARD_NS: AtomicU64 = AtomicU64::new(0);
static VIEW_PAGES: AtomicU64 = AtomicU64::new(0);
/// When the current second began (milliseconds since [`view_clock`]'s start, plus 1; 0: none).
static VIEW_SINCE_MS: AtomicU64 = AtomicU64::new(0);
static VIEW_SECONDS: AtomicU64 = AtomicU64::new(0);

fn view_clock() -> u64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64 + 1
}

/// Whether a second that began at `since` (0: none yet) is over at `now` (both [`view_clock`]).
fn second_over(since: u64, now: u64) -> bool {
    since != 0 && now.saturating_sub(since) >= 1000
}

fn nanos(d: std::time::Duration) -> u64 {
    d.as_nanos().min(u128::from(u64::MAX)) as u64
}

/// With [`WATCH_VIEW_UNLOCKED`] on, after one view refresh: how long it waited for the journal's
/// write lock, how long it guarded with the lock not held, and how many pages it noted. Once a
/// second at most, a black-box event (code 844 `amd.watch_view`, p = [view refreshes, journal
/// wait µs, guarding µs, pages] for that second) and, at the first second and each power of two of
/// them, the log line "write-watch journal lock wait Y ms, view refreshes N".
pub(crate) fn view_refresh(wait: std::time::Duration, guarding: std::time::Duration, pages: usize) {
    VIEW_REFRESHES.fetch_add(1, Relaxed);
    VIEW_WAIT_NS.fetch_add(nanos(wait), Relaxed);
    VIEW_GUARD_NS.fetch_add(nanos(guarding), Relaxed);
    VIEW_PAGES.fetch_add(pages as u64, Relaxed);
    let now = view_clock();
    let since = VIEW_SINCE_MS.load(Relaxed);
    if since == 0 {
        let _ = VIEW_SINCE_MS.compare_exchange(0, now, Relaxed, Relaxed);
        return;
    }
    if !second_over(since, now) || VIEW_SINCE_MS.compare_exchange(since, now, Relaxed, Relaxed).is_err() {
        return;
    }
    let refreshes = VIEW_REFRESHES.swap(0, Relaxed);
    let wait_us = VIEW_WAIT_NS.swap(0, Relaxed) / 1000;
    let guard_us = VIEW_GUARD_NS.swap(0, Relaxed) / 1000;
    let pages = VIEW_PAGES.swap(0, Relaxed);
    let seconds = VIEW_SECONDS.fetch_add(1, Relaxed) + 1;
    super::event(WATCH_VIEW_CODE, 0, [refreshes, wait_us, guard_us, pages]);
    if seconds.is_power_of_two() {
        let (wait_ms, guard_ms) = (wait_us as f64 / 1000.0, guard_us as f64 / 1000.0);
        tracing::info!(
            refreshes,
            wait_us,
            guard_us,
            pages,
            seconds,
            "write-watch journal lock wait {wait_ms:.3} ms, view refreshes {refreshes} (guarding {guard_ms:.3} ms \
             outside the lock, pages {pages}; over {:.1} s; CMAC_AMD_WATCH_VIEW_UNLOCKED, said at powers of two)",
            (now - since) as f64 / 1000.0
        );
    }
}

/// sc-streaming-10's black-box code: `amd.wc_heap`.
pub const WC_HEAP_CODE: u16 = 845;

/// sc-streaming-10 (2026-12-26): `CMAC_AMD_WC_WARM` on an AMD card keeps the title's
/// write-combined heap warm (`crate::wcdemand`): a bitmap of the pages it committed lets an
/// allocation whose pages are all committed skip `VirtualAlloc`, and the pages a free gives back
/// stay committed in a queue of at most [`crate::wcdemand::WARM_BUDGET`] bytes (256 MiB), the
/// oldest decommitted first and only where no live allocation reaches. Only commits and
/// decommits move: no allocation's address, size or bytes the title writes change, the title
/// relies on no allocation being cleared (the module's own reading), and a freed range staying
/// readable is what the console does, so the picture does not change. Off by default and on
/// every other card: each allocation commits and each free decommits, as before.
pub static WC_WARM: super::Switch = super::Switch::new("CMAC_AMD_WC_WARM");

/// What one second of the warm heap did (`crate::wcdemand`, with [`WC_WARM`] on).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct WcSecond {
    /// `VirtualAlloc` calls made, and allocations whose pages were all committed (none made).
    pub commits: u64,
    pub skipped: u64,
    /// `VirtualFree` calls made by the warm queue, and the nanoseconds in each kind.
    pub decommits: u64,
    pub commit_ns: u64,
    pub decommit_ns: u64,
    /// Bytes in the warm queue now (an upper bound: a range reused since is still counted).
    pub warm: u64,
}

/// The current second of the warm heap, and the seconds reported.
static WC_SINCE_MS: AtomicU64 = AtomicU64::new(0);
static WC_SECONDS: AtomicU64 = AtomicU64::new(0);

/// With [`WC_WARM`] on, from the heap's commit or free (under its live allocations' lock), with
/// `take` the counts of the second so far (it is called, and the counts reset, only when the
/// second is over). Once a second at most, a black-box event (code 845 `amd.wc_heap`, aux 0,
/// p = [commits | skipped << 32, commit µs | decommit µs << 32, decommits, warm bytes]) and, at
/// the first second and each power of two of them, the log line "wc heap: commits N (ms),
/// decommits M (ms), warm MB".
pub(crate) fn wc_heap_second(take: impl FnOnce() -> WcSecond) {
    let now = view_clock();
    let since = WC_SINCE_MS.load(Relaxed);
    if since == 0 {
        let _ = WC_SINCE_MS.compare_exchange(0, now, Relaxed, Relaxed);
        return;
    }
    if !second_over(since, now) || WC_SINCE_MS.compare_exchange(since, now, Relaxed, Relaxed).is_err() {
        return;
    }
    let s = take();
    let seconds = WC_SECONDS.fetch_add(1, Relaxed) + 1;
    let pack = mudskipper_blackbox::payload::pack_u32x2;
    super::event(
        WC_HEAP_CODE,
        0,
        [
            pack(s.commits, s.skipped),
            pack(s.commit_ns / 1000, s.decommit_ns / 1000),
            s.decommits,
            s.warm,
        ],
    );
    if seconds.is_power_of_two() {
        let (commit_ms, decommit_ms) = (s.commit_ns as f64 / 1e6, s.decommit_ns as f64 / 1e6);
        tracing::info!(
            commits = s.commits,
            skipped = s.skipped,
            decommits = s.decommits,
            warm = s.warm,
            seconds,
            "wc heap: commits {} ({commit_ms:.3} ms), decommits {} ({decommit_ms:.3} ms), warm {} MB \
             (allocations already committed {}; over {:.1} s; CMAC_AMD_WC_WARM, said at powers of two)",
            s.commits,
            s.decommits,
            s.warm >> 20,
            s.skipped,
            (now - since) as f64 / 1000.0
        );
    }
}

/// This lane's rows on the `CMAC_CARD_TIMES` costs line ([`super::card_rows`]): none yet.
pub fn card_rows(_frames: f64, _rows: &mut Vec<super::CardRow>) {}

#[cfg(test)]
mod tests {
    use super::*;

    /// The off path (switch unset, or another card than AMD's): every held frame-heap fill is
    /// counted and one in 64 is sampled, the first included, as before the switch.
    #[test]
    fn with_the_switch_off_every_fill_is_counted_and_one_in_64_sampled() {
        let fills = AtomicU64::new(0);
        let sampled: Vec<u64> = (0..200u64).filter(|_| sample_this(false, &fills, 64)).collect();
        assert_eq!(sampled.len(), 4, "fills 0, 64, 128 and 192");
        assert_eq!(fills.load(Relaxed), 200, "the shared counter counts every fill");
    }

    #[test]
    fn with_the_switch_on_nothing_is_sampled_or_counted() {
        let fills = AtomicU64::new(7);
        assert!((0..200).all(|_| !sample_this(true, &fills, 64)));
        assert_eq!(fills.load(Relaxed), 7, "the shared counter is not touched");
    }

    #[test]
    fn the_switch_is_off_unset_and_on_another_card() {
        for amd in [false, true] {
            crate::amd_speed::test_card(amd, || {
                // Never set in the tests.
                assert!(!FILL_SAMPLE_OFF.on());
            });
        }
        assert!(!crate::amd_speed::on_for(true, false), "set, on another card: the sample stays on");
        assert_eq!(FILL_SAMPLE_OFF.name(), "CMAC_AMD_FILL_SAMPLE_OFF");
        assert!(crate::amd_speed::plan_code(FILL_SAMPLE_OFF_CODE));
        assert_eq!(
            mudskipper_blackbox::schema::reserved_events::speed_plan_lane(FILL_SAMPLE_OFF_CODE),
            mudskipper_blackbox::schema::reserved_events::speed_plan_lane(848),
            "the lane's own range"
        );
    }

    #[test]
    fn said_at_the_first_list_and_at_powers_of_two() {
        assert!(passed_power_of_two(0, 3));
        assert!(passed_power_of_two(3, 4));
        assert!(!passed_power_of_two(4, 7));
        assert!(passed_power_of_two(7, 9));
        assert!(passed_power_of_two(9, 40));
        assert!(!passed_power_of_two(40, 40));
    }

    /// sc-streaming-21: unset, or on another card than AMD's, the pass over released targets is
    /// the full one it was (`descriptor::host` tests the slots met are the same either way).
    #[test]
    fn the_sparse_sweep_is_off_unset_and_on_another_card() {
        for amd in [false, true] {
            crate::amd_speed::test_card(amd, || {
                // Never set in the tests.
                assert!(!SPARSE_SWEEP.on());
            });
        }
        assert!(!crate::amd_speed::on_for(true, false), "set, on another card: the full pass");
        assert_eq!(SPARSE_SWEEP.name(), "CMAC_AMD_SPARSE_SWEEP");
        assert!(crate::amd_speed::plan_code(RELEASED_SWEEP_CODE));
        assert_ne!(RELEASED_SWEEP_CODE, FILL_SAMPLE_OFF_CODE);
        assert_eq!(
            mudskipper_blackbox::schema::reserved_events::speed_plan_lane(RELEASED_SWEEP_CODE),
            mudskipper_blackbox::schema::reserved_events::speed_plan_lane(841),
            "the lane's own range"
        );
    }

    /// sc-barriers-11, the off path (switch unset, or another card): the look is the locked one
    /// alone, the bit is never read, and every slot is mirrored or left exactly as before.
    #[test]
    fn with_the_slot_batch_off_the_look_is_the_locked_one() {
        for locked in [false, true] {
            let mut bit_read = false;
            let mut lock_taken = false;
            let look = returning_look(
                false,
                || {
                    bit_read = true;
                    !locked
                },
                || {
                    lock_taken = true;
                    locked
                },
            );
            assert_eq!(look, if locked { Returning::Mirror } else { Returning::Nothing });
            assert!(!bit_read, "the bit is not read with the switch off");
            assert!(lock_taken, "every slot is asked under its lock");
        }
        assert!(!slot_batch_timed(false, false), "nothing timed or counted with both off");
        for amd in [false, true] {
            // Unset it is in the AMD defaults table (2026-12-27): on an AMD card only.
            crate::amd_speed::test_card(amd, || assert_eq!(SLOT_BATCH.on(), amd));
        }
        assert!(!crate::amd_speed::on_for(true, false), "set, on another card: the locked look");
        assert_eq!(SLOT_BATCH.name(), "CMAC_AMD_SLOT_BATCH");
    }

    #[test]
    fn with_the_slot_batch_on_a_clear_bit_takes_no_lock() {
        let mut lock_taken = false;
        assert_eq!(
            returning_look(true, || false, || {
                lock_taken = true;
                true
            }),
            Returning::SkippedByBit
        );
        assert!(!lock_taken);
        assert_eq!(returning_look(true, || true, || true), Returning::Mirror);
        assert_eq!(returning_look(true, || true, || false), Returning::Nothing);
        assert!(slot_batch_timed(true, false) && slot_batch_timed(false, true));
        assert!(crate::amd_speed::plan_code(SLOT_BATCH_CODE));
        assert!(![FILL_SAMPLE_OFF_CODE, RELEASED_SWEEP_CODE].contains(&SLOT_BATCH_CODE));
        assert_eq!(
            mudskipper_blackbox::schema::reserved_events::speed_plan_lane(SLOT_BATCH_CODE),
            mudskipper_blackbox::schema::reserved_events::speed_plan_lane(848),
            "the lane's own range"
        );
    }

    /// sc-streaming-12, the off path (switch unset, or another card): no page is ever held, so a
    /// guarding's answer is exactly the one it gave before.
    #[test]
    fn with_the_watch_view_switch_off_a_guarding_answers_as_before() {
        let empty = BTreeMap::new();
        for written in [vec![], vec![3, 4, 9], vec![9, 3]] {
            let mut got = written.clone();
            pending_into(&empty, 0, 100, &mut got);
            assert_eq!(got, written, "left exactly as it was, order included");
        }
        for amd in [false, true] {
            crate::amd_speed::test_card(amd, || assert!(!WATCH_VIEW_UNLOCKED.on()));
        }
        assert!(!crate::amd_speed::on_for(true, false), "set, on another card: under the lock");
        assert_eq!(WATCH_VIEW_UNLOCKED.name(), "CMAC_AMD_WATCH_VIEW_UNLOCKED");
        assert!(crate::amd_speed::plan_code(WATCH_VIEW_CODE));
        assert!(![FILL_SAMPLE_OFF_CODE, RELEASED_SWEEP_CODE, SLOT_BATCH_CODE].contains(&WATCH_VIEW_CODE));
        assert_eq!(
            mudskipper_blackbox::schema::reserved_events::speed_plan_lane(WATCH_VIEW_CODE),
            mudskipper_blackbox::schema::reserved_events::speed_plan_lane(841),
            "the lane's own range"
        );
    }

    #[test]
    fn held_pages_join_answers_in_their_range_and_go_when_every_holder_lets_go() {
        let mut pending = BTreeMap::new();
        hold_pending(&mut pending, &[5, 6]);
        hold_pending(&mut pending, &[6, 20]);
        let mut got = vec![2, 6];
        pending_into(&pending, 0, 10, &mut got);
        assert_eq!(got, vec![2, 5, 6], "in order, no repeats, only the range's");
        release_pending(&mut pending, &[5, 6]);
        assert_eq!(pending.keys().copied().collect::<Vec<_>>(), vec![6, 20], "6 is still held once");
        release_pending(&mut pending, &[6, 20]);
        assert!(pending.is_empty());
        release_pending(&mut pending, &[6]);
        assert!(pending.is_empty(), "letting go twice does nothing");
    }

    /// A model of two refreshes of the same view block P (written by the title): A guards with
    /// the journal unlocked, then B guards (finding P clean, as A re-guarded it) and takes the
    /// journal first, then A notes P. Without the held pages B would miss P; with them B copies
    /// it, and A's later note keeps the journal's number rising.
    #[test]
    fn an_unlocked_guarding_never_hides_a_write() {
        const P: usize = 7;
        struct Model {
            dirty: std::collections::BTreeSet<usize>,
            pending: BTreeMap<usize, u32>,
            asked: u64,
            journal: BTreeMap<usize, u64>,
        }
        // A guarding of pages 0..16: takes the dirty ones (they are clean after), adds the held.
        fn guard(m: &mut Model, hold: bool, with_pending: bool) -> Vec<usize> {
            let mut w: Vec<usize> = std::mem::take(&mut m.dirty).into_iter().collect();
            if with_pending {
                pending_into(&m.pending, 0, 16, &mut w);
                if hold {
                    hold_pending(&mut m.pending, &w);
                }
            }
            w
        }
        // The journal turn: number the asking, note the pages, return what the copy sees.
        fn note(m: &mut Model, pages: &[usize]) -> (u64, Vec<(usize, u64)>) {
            m.asked += 1;
            for &p in pages {
                m.journal.insert(p, m.asked);
            }
            (m.asked, m.journal.range(0..16).map(|(&p, &w)| (p, w)).collect())
        }
        for with_pending in [false, true] {
            let mut m = Model {
                dirty: [P].into(),
                pending: BTreeMap::new(),
                asked: 0,
                journal: BTreeMap::new(),
            };
            // B's copy last took the block at asking 0.
            let b_taken = 0;
            let a = guard(&mut m, true, with_pending);
            let b = guard(&mut m, false, with_pending);
            let (_, b_sees) = note(&mut m, &b);
            let b_copies_p = b_sees.iter().any(|&(p, w)| p == P && w > b_taken);
            let (a_now, a_sees) = note(&mut m, &a);
            if with_pending {
                release_pending(&mut m.pending, &a);
                assert!(b_copies_p, "B copies the page A's guarding took");
                assert!(m.pending.is_empty());
            } else {
                assert!(!b_copies_p, "the hazard the held pages close is real");
            }
            assert!(a_sees.contains(&(P, a_now)), "A copies it too");
        }
    }

    #[test]
    fn the_watch_view_line_comes_once_a_second_at_most() {
        assert!(!second_over(0, 5000), "no second begun yet");
        assert!(!second_over(10, 1009));
        assert!(second_over(10, 1010));
    }
}
