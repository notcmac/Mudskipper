//! Parts of the record reads and writes from vodka (skuza-oss/vodka) v0.9.0, commit
//! e71f45a, `crates/larp-gpu/src/descriptor.rs`, GPL-3.0-or-later. Ported 2026-12-22.
//!
//! - `CMAC_DESCRIPTOR_COARSE_STRIPES` (vodka e0a93bd `stripe_shift` and `copy_view_runs`,
//!   28f8fff `copy_stripe_runs`): the records in one 256 bytes of a heap (eight views,
//!   sixteen samplers) share one counter of writes ([`super::Stripe`]), and a copy of
//!   several counts once for each such group it crosses, not once a record.
//! - `CMAC_DESC_READ_YIELD` (vodka 7a81222 `yield_on_retry`): a reader that keeps meeting a
//!   write gives its processor away four times before it goes on spinning.
//! - `CMAC_DESCRIPTOR_SINGLE_PASS` (vodka a597aec `read_records_single_pass`): the batched
//!   reads check each record as it is read.
//! - `CMAC_COPY_SIMPLE_FAST_WRITE` (vodka ed4d78b and fcdd0d9 `copy_range` and
//!   `copy_with_header`): a copy looks its heap up once, not once a record, and a slot made
//!   from the very record copied is passed over without the record being read back.
//!
//! Each is on unless its switch is `0` (vodka 0.9.0 ships all but the single pass on; the
//! owner's word of 2026-12-22 is all of them): with `0` every read, write and copy is what
//! it was.
//!
//! None of these keeps an answer from one call to the next. What a reader may take is
//! decided by the record's stripe alone: a record read while a write of its stripe is under
//! way, or with one finished since, is read again. That holds while every writer and every
//! reader finds the same stripe for a record, so the mapping is chosen once for the run.

use std::sync::OnceLock;

use super::{SAMPLERS, STRIPE_DONE, STRIPE_WRITERS, VIEWS_KIND, Writing, host, mirror, stripe};

/// With the coarse stripes, how many 32-byte slots share a counter, as a shift: eight.
pub(super) const COARSE_STRIPE_SHIFT: u32 = 3;

/// The shift [`super::stripe`] adds to a slot's 32 bytes: one choice for the run, taken at
/// the first record read or written, for every writer and reader alike (the title's writes,
/// the copies, the slots given back, the batched reads). `CMAC_DESCRIPTOR_COARSE_STRIPES`.
#[inline(always)]
pub(super) fn stripe_shift() -> u32 {
    static SHIFT: OnceLock<u32> = OnceLock::new();
    *SHIFT.get_or_init(|| {
        if asked("CMAC_DESCRIPTOR_COARSE_STRIPES", "the records in 256 bytes share a write counter") {
            COARSE_STRIPE_SHIFT
        } else {
            0
        }
    })
}

/// Whether switch `name` is on: unless it is `0`, `off` or `false`; said in the log if it
/// is off.
#[cold]
fn asked(name: &str, what: &str) -> bool {
    let on = unless_off(std::env::var(name).ok().as_deref());
    if !on {
        tracing::info!("perf: off: {what} ({name}=0)");
    }
    on
}

fn unless_off(value: Option<&str>) -> bool {
    value.is_none_or(|v| !matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false"))
}

/// The runs a copy of `count` records of `STEP` bytes to `dst` is made in, each as (its
/// first record in the order of the copy, how many): one for each 256 bytes of the
/// destination the copy crosses, by the address a record starts at, as [`super::stripe`]
/// groups them (a placed heap need not start on a boundary). `back`: from the last record
/// to the first, as a copy whose destination overlaps its source past its start is made.
fn stripe_runs<const STEP: u64>(dst: u64, count: u32, back: bool) -> impl Iterator<Item = (u32, u32)> {
    const { assert!(matches!(STEP, 16 | 32)) };
    let slots = (32 << COARSE_STRIPE_SHIFT) / STEP as u32;
    let mut left = count;
    std::iter::from_fn(move || {
        if left == 0 {
            return None;
        }
        let first = if back { left - 1 } else { count - left };
        let handle = dst + u64::from(first) * STEP;
        let within = (handle / STEP) as u32 & (slots - 1);
        let n = left.min(if back { within + 1 } else { slots - within });
        left -= n;
        Some((first, n))
    })
}

/// vodka's `copy_stripe_runs`: one count of a write for each group of records, held over
/// the copies of that group and let go before the next ([`stripe_runs`]); the records are
/// copied in the order a copy of the whole range would (`copy` gets each record's number).
/// `copy` only copies bytes: it reads no record through its stripe and waits for nothing.
/// It also gets the stripe's word before the group's write.
#[inline]
fn copy_stripe_runs<const STEP: u64>(dst: u64, count: u32, back: bool, mut copy: impl FnMut(u32, u64)) {
    debug_assert_eq!(stripe_shift(), COARSE_STRIPE_SHIFT);
    for (first, n) in stripe_runs::<STEP>(dst, count, back) {
        let (_writing, before) = begin_write(dst + u64::from(first) * STEP);
        for k in 0..n {
            copy(if back { first - k } else { first + k }, before);
        }
    }
}

/// [`super::writing`], with the stripe's word as it was before this write (vodka's
/// `begin_write`).
#[inline]
fn begin_write(handle: u64) -> (Writing, u64) {
    use std::sync::atomic::{Ordering, fence};
    let stripe = stripe(handle);
    let before = stripe.fetch_add(1, Ordering::Relaxed);
    // The count is seen before any of the record's words.
    fence(Ordering::Release);
    (Writing(stripe), before)
}

/// The copies of [`super::copy_simple`]: `count` records of `step` bytes from `src` to
/// `dst`, each write counted in its stripe; `back` as [`stripe_runs`]. With the coarse
/// stripes a copy of several views or samplers counts once a group; else, and for one
/// record or any other kind, once a record, as before. `copy` copies one record, by its
/// number, and gets the stripe's word before the write that covers it.
#[inline]
fn copy_records(count: u32, dst: u64, step: u64, back: bool, kind: u32, mut copy: impl FnMut(u32, u64)) {
    if count > 1 && stripe_shift() == COARSE_STRIPE_SHIFT {
        match (kind, step) {
            (VIEWS_KIND, 32) => return copy_stripe_runs::<32>(dst, count, back, copy),
            (SAMPLERS, 16) => return copy_stripe_runs::<16>(dst, count, back, copy),
            _ => {}
        }
    }
    for k in 0..count {
        let i = if back { count - 1 - k } else { k };
        let (_writing, before) = begin_write(dst + u64::from(i) * step);
        copy(i, before);
    }
}

/// Where a copy's records go, as [`super::shader_slot`] finds each: all into one heap
/// that has its host heap already, from this slot on; into no shader-visible heap; or not
/// known for the whole copy (each record is looked up by itself, as before).
enum CopyTo<'a> {
    Host(&'a host::HostHeap, u32),
    NoHeap,
    Each,
}

/// vodka's `copy_range`. The first heap in the list that meets the copy has to hold all of
/// it: that is the heap [`super::shader_slot`] gives for each of its records, where heaps
/// the title placed overlap too. A heap with no host heap yet is left to
/// [`super::mirror`], which notes the slot for the heap's making.
fn copy_to<'a>(dst: u64, count: u32, step: u64, kind: u32) -> CopyTo<'a> {
    use std::sync::atomic::Ordering::Acquire;
    let end = dst.saturating_add(u64::from(count) * step);
    // SAFETY: null, or a list published for the run.
    let Some(heaps) = (unsafe { super::SHADER_HEAPS_READ.load(Acquire).as_ref() }) else { return CopyTo::NoHeap };
    let Some(&(start, limit, at)) = heaps.iter().find(|&&(from, to, _)| from < end && dst < to) else {
        return CopyTo::NoHeap;
    };
    if start > dst || limit < end {
        return CopyTo::Each;
    }
    // SAFETY: as in `super::shader_slot`.
    let heap = unsafe { &*(at as *const super::Heap) };
    match (heap.index(dst), heap.host.get()) {
        (Some(first), Some(Some(host)))
            if heap.desc.kind == kind && heap.handle(first) == Some(dst) && count <= heap.desc.count - first =>
        {
            CopyTo::Host(host, first)
        }
        _ => CopyTo::Each,
    }
}

/// vodka's `copy_with_header`: one view's or sampler's record copied, and the three words
/// of its header as they were stored. The header is read before the rest is moved, so a
/// source that overlaps its destination within one record is copied whole.
#[inline]
fn copy_with_header(dst: u64, src: u64, step: u64) -> [u32; 3] {
    debug_assert!(matches!(step, 16 | 32));
    let head = super::read_words::<4>(src);
    // SAFETY: both slots hold `step` bytes; a placed heap's need not be aligned.
    unsafe {
        if step == 32 {
            std::ptr::copy((src + 16) as *const u8, (dst + 16) as *mut u8, 16);
        }
        (dst as *mut [u32; 4]).write_unaligned(head);
    }
    [head[0], head[1], head[2]]
}

/// The most records whose headers a copy keeps for its own second walk.
const SHORT_COPY: usize = 32;

/// The work of [`super::copy_simple`] between the notes to the tables: the records copied,
/// then each host slot made of what was written.
///
/// With `CMAC_COPY_SIMPLE_FAST_WRITE` the heap is found once, and a short copy keeps the
/// headers it stored: where the record's stripe shows this copy's write and no other since
/// (its word is the one before the write with one write done more), the header is the
/// record's still, and `host::HostHeap::mirror_copied` may tell by it that the slot shows
/// that very view already. Any other write in the stripe, done or under way, and the
/// record is read again as before. The header never makes a slot: a making always reads
/// the record under the slot's lock.
pub(super) fn copy_and_mirror(count: u32, dst: u64, src: u64, step: u64, back: bool, kind: u32) {
    copy_and_mirror_as(count, dst, src, step, back, kind, copy_fast_write());
}

fn copy_and_mirror_as(count: u32, dst: u64, src: u64, step: u64, back: bool, kind: u32, fast: bool) {
    let at = |i: u32| u64::from(i) * step;
    let copy_one = |i: u32| {
        // SAFETY: both ranges are descriptor slots the title owns.
        unsafe { std::ptr::copy((src + at(i)) as *const u8, (dst + at(i)) as *mut u8, step as usize) };
    };
    let to = if fast && count != 0 && matches!(kind, VIEWS_KIND | SAMPLERS) {
        copy_to(dst, count, step, kind)
    } else {
        CopyTo::Each
    };
    match to {
        CopyTo::Host(host, first) if count as usize <= SHORT_COPY => {
            // (0 for the header: no record's tag, so an entry not written matches nothing.)
            let mut kept = [([0u32; 3], 0u64); SHORT_COPY];
            copy_records(count, dst, step, back, kind, |i, before| {
                kept[i as usize] = (copy_with_header(dst + at(i), src + at(i), step), before.wrapping_add(STRIPE_DONE));
            });
            for (i, &(header, expected)) in (0..count).zip(&kept) {
                let handle = dst + at(i);
                let still = expected & STRIPE_WRITERS == 0
                    && stripe(handle).load(std::sync::atomic::Ordering::Acquire) == expected;
                host.mirror_copied(first + i, handle, still.then_some(header));
            }
        }
        CopyTo::Host(host, first) => {
            copy_records(count, dst, step, back, kind, |i, _| copy_one(i));
            for i in 0..count {
                host.mirror_copied(first + i, dst + at(i), None);
            }
        }
        CopyTo::NoHeap => {
            copy_records(count, dst, step, back, kind, |i, _| copy_one(i));
            // (Nothing to make, as `mirror` would find record by record. Asked again with
            // the bytes there, as `mirror` asks: a heap that joined the list since may have
            // been made from what lay there before.)
            if !matches!(copy_to(dst, count, step, kind), CopyTo::NoHeap) {
                for i in 0..count {
                    mirror(dst + at(i), host::By::Write);
                }
            }
        }
        CopyTo::Each => {
            copy_records(count, dst, step, back, kind, |i, _| copy_one(i));
            for i in 0..count {
                mirror(dst + at(i), host::By::Write);
            }
        }
    }
}


/// The spins at which a reader gives its processor away: the 64th, 80th, 96th and 112th
/// in a row without a whole read (vodka's `READ_RECORD_YIELD` to `READ_RECORD_SPINS`).
fn yield_spin(spins: u32) -> bool {
    (64..128).contains(&spins) && spins.is_multiple_of(16)
}

/// vodka's `yield_on_retry`: whether a reader at its `spins`-th spin in a row gives its
/// processor away ([`yield_spin`]) and does not spin: four chances for a writer that lost
/// its processor to run, before the reader goes on (or waits, `CMAC_DESCRIPTOR_PARK`). The
/// switch is read at the first such spin, not at a read that meets nothing.
#[inline]
pub(super) fn yield_on_retry(spins: u32) -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    yield_spin(spins) && *ENABLED.get_or_init(|| asked("CMAC_DESC_READ_YIELD", "a record's reader yields before it spins on"))
}

/// `CMAC_DESCRIPTOR_SINGLE_PASS`.
pub(super) fn single_pass() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| asked("CMAC_DESCRIPTOR_SINGLE_PASS", "batched record reads check each record as it is read"))
}

/// `CMAC_COPY_SIMPLE_FAST_WRITE`.
fn copy_fast_write() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| asked("CMAC_COPY_SIMPLE_FAST_WRITE", "a copy of views looks its heap up once"))
}

/// vodka's `read_records_single_pass`: the record of each of `entries` (at `handle_of`; 0
/// or too near the end of the address space: zeros) read and checked by itself
/// ([`super::read_striped`]), with no second walk over the batch. A handle met twice is
/// read twice.
#[inline]
pub(super) fn read_records_single_pass<T, O>(
    entries: &[T],
    out: &mut [O],
    handle_of: impl Fn(&T) -> u64,
    mut read: impl FnMut(u64) -> [u32; 8],
    pack: impl Fn([u64; 4]) -> O,
) {
    assert_eq!(entries.len(), out.len());
    for (entry, slot) in entries.iter().zip(out) {
        let handle = handle_of(entry);
        *slot = if handle == 0 || handle > u64::MAX - 31 {
            pack([0; 4])
        } else {
            // SAFETY: both arrays have identical size and admit every bit pattern.
            pack(unsafe { std::mem::transmute::<[u32; 8], [u64; 4]>(super::read_striped(handle, &mut read)) })
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    use super::super::writing;

    /// The run's choice, and what it means for [`stripe`]: with the coarse
    /// stripes the records that start in one 256 bytes share a counter and the next 256
    /// bytes have another; without, every 32-byte slot has its own. (vodka e0a93bd's
    /// `heap_offsets_and_old_two_kib_aliases_use_independent_stripes`.)
    #[test]
    fn the_records_of_one_256_bytes_share_a_stripe_exactly_when_coarse() {
        let coarse = stripe_shift() == COARSE_STRIPE_SHIFT;
        assert_eq!(coarse, unless_off(std::env::var("CMAC_DESCRIPTOR_COARSE_STRIPES").ok().as_deref()));
        assert!(unless_off(None) && unless_off(Some("1")) && !unless_off(Some(" 0 ")) && !unless_off(Some("Off")));
        let base = 0x1234_0000;
        for i in 1..8 {
            assert_eq!(std::ptr::eq(stripe(base), stripe(base + i * 32)), coarse);
        }
        for step in [256, 2048, 4096, 131072, 1048576] {
            assert!(!std::ptr::eq(stripe(base), stripe(base + step)));
        }
        // A sampler's two halves of a view's slot, and a record's later bytes.
        assert!(std::ptr::eq(stripe(base), stripe(base + 16)));
    }

    /// vodka e0a93bd's `coarse_runs_cover_each_slot_once_and_publish_one_completion_per_group`,
    /// the runs themselves: every record once, in the order of the copy, and a run never
    /// leaves the 256 bytes its first record starts in, whose start is the stripe's.
    #[test]
    fn the_runs_cover_each_record_once_in_copy_order_and_end_at_a_group_s_end() {
        fn check<const STEP: u64>() {
            for back in [false, true] {
                for offset in 0..(256 / STEP) {
                    // (A placed heap need not start on a boundary.)
                    for dst in [0x1234_0000 + offset * STEP, 0x1234_0007 + offset * STEP] {
                        for count in 0..=40u32 {
                            let mut order = Vec::new();
                            let mut groups = Vec::new();
                            for (first, n) in stripe_runs::<STEP>(dst, count, back) {
                                assert!(n > 0);
                                let group = |i: u32| (dst + u64::from(i) * STEP) >> 8;
                                for k in 0..n {
                                    let i = if back { first - k } else { first + k };
                                    assert_eq!(group(i), group(first), "a run within one group");
                                    order.push(i);
                                }
                                groups.push(group(first));
                            }
                            let mut expected: Vec<u32> = (0..count).collect();
                            if back {
                                expected.reverse();
                            }
                            assert_eq!(order, expected);
                            // One run a group: no group is counted twice.
                            assert!(groups.windows(2).all(|w| w[0] != w[1]));
                        }
                    }
                }
            }
        }
        check::<32>();
        check::<16>();
    }

    /// Runs test `name` of this file in a process of its own with switch `switch` at `value`
    /// (each switch is read once a run).
    fn in_a_run_with(switch: &str, value: &str, name: &str) {
        let out = std::process::Command::new(std::env::current_exe().expect("this test binary"))
            .args(["--exact", &format!("descriptor::stripes::tests::{name}"), "--test-threads=1"])
            .env(switch, value)
            .output()
            .expect("the test binary started again");
        let said = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success() && said.contains("1 passed"), "{said}{}", String::from_utf8_lossy(&out.stderr));
    }

    /// The tests here whose outcome the stripes decide, with a stripe of its own for each
    /// slot.
    #[test]
    fn without_the_coarse_stripes_too() {
        if stripe_shift() != 0 {
            for name in [
                "the_records_of_one_256_bytes_share_a_stripe_exactly_when_coarse",
                "a_reader_waits_for_a_write_of_its_group_and_not_for_the_next_group_s",
                "a_copy_keeps_order_and_bytes_where_it_overlaps_itself",
                "a_header_kept_is_used_only_while_no_other_write_met_its_stripe",
            ] {
                in_a_run_with("CMAC_DESCRIPTOR_COARSE_STRIPES", "0", name);
            }
        }
    }

    /// vodka's `copy_simple_preserves_overlap_pending_order_and_partial_placements`, the
    /// bytes: a copy over itself, either way, short and long, by one count a record or a
    /// group, with the headers kept or not, leaves what a move of the whole range leaves.
    #[test]
    fn a_copy_keeps_order_and_bytes_where_it_overlaps_itself() {
        for fast in [false, true] {
            for (kind, step) in [(VIEWS_KIND, 32u64), (SAMPLERS, 16)] {
                for count in [1u32, 2, 7, 8, 9, 31, 32, 33, 60] {
                    for (from, to) in [(0u64, 1u64), (1, 0), (0, 9), (9, 0), (3, 64), (4, 4)] {
                        let mut memory: Vec<u128> = (0..260u128).map(|i| i.wrapping_mul(0x0123_4567_89AB_CDEF_1357)).collect();
                        let base = memory.as_ptr() as u64;
                        let mut want = memory.clone();
                        let per = (step / 16) as usize;
                        want.copy_within(from as usize * per..(from as usize + count as usize) * per, to as usize * per);
                        let (dst, src) = (base + to * step, base + from * step);
                        let back = dst > src && dst < src + u64::from(count) * step;
                        copy_and_mirror_as(count, dst, src, step, back, kind, fast);
                        assert_eq!(std::hint::black_box(&mut memory), &mut want, "{fast} {kind} {count} {from} {to}");
                    }
                }
            }
        }
    }

    /// The heap of a whole copy, as `shader_slot` finds it for each record: none where no
    /// heap is met, and "each by itself" for a heap that has no host heap yet, for one that
    /// holds a part of the copy only, and for records of another kind.
    #[test]
    fn a_copy_s_heap_is_the_one_each_of_its_records_has() {
        let mut heap = super::super::test_view_heap();
        heap.start = 0x7E_1234_0000;
        let (start, end) = (heap.start, heap.end());
        let at = std::ptr::from_ref(&*heap) as usize;
        super::super::shader_heaps_change(|heaps| heaps.push((start, end, at)));
        let each = |dst, count, kind| matches!(copy_to(dst, count, 32, kind), CopyTo::Each);
        assert!(each(start, 4, VIEWS_KIND), "no host heap yet: `mirror` queues the slots");
        assert!(each(start - 32, 2, VIEWS_KIND) && each(end - 32, 2, VIEWS_KIND));
        assert!(each(start, 4, SAMPLERS));
        for (dst, count) in [(start - 64, 2), (end, 3)] {
            assert!(matches!(copy_to(dst, count, 32, VIEWS_KIND), CopyTo::NoHeap));
        }
        super::super::shader_heaps_change(|heaps| heaps.retain(|h| h.2 != at));
    }
    /// What ends a kept header: any other write of the record's stripe, done or under way,
    /// between the copy and the look. (`copy_and_mirror_as`'s own test, put to a stripe.)
    #[test]
    fn a_header_kept_is_used_only_while_no_other_write_met_its_stripe() {
        let slots = Slots::new(5);
        let handle = slots.at(2);
        let still = |expected: u64| {
            expected & STRIPE_WRITERS == 0 && stripe(handle).load(std::sync::atomic::Ordering::Acquire) == expected
        };
        // (Another test's write may meet the same stripe now and then: tried again.)
        let kept = (0..64).any(|_| {
            let (guard, before) = begin_write(handle);
            assert!(!still(before.wrapping_add(STRIPE_DONE)), "this write is still under way");
            drop(guard);
            still(before.wrapping_add(STRIPE_DONE))
        });
        assert!(kept, "with this write alone since, the header is the record's");
        let (guard, before) = begin_write(handle);
        drop(guard);
        let other = writing(handle);
        assert!(!still(before.wrapping_add(STRIPE_DONE)), "another write under way");
        drop(other);
        assert!(!still(before.wrapping_add(STRIPE_DONE)), "another write done");
        // A copy that began while another was under way has no header to trust at all.
        let first = writing(handle);
        let (second, before) = begin_write(handle);
        drop(second);
        drop(first);
        assert_ne!(before.wrapping_add(STRIPE_DONE) & STRIPE_WRITERS, 0);
    }

    #[repr(align(256))]
    struct Slots([[AtomicU64; 4]; 16]);

    impl Slots {
        fn new(value: u64) -> Self {
            Slots(std::array::from_fn(|_| std::array::from_fn(|_| AtomicU64::new(value))))
        }

        fn at(&self, i: usize) -> u64 {
            self.0.as_ptr() as u64 + i as u64 * 32
        }
    }

    /// vodka e0a93bd's `coarse_neighbors_share_writer_counts_up_to_the_boundary`: a reader
    /// of a record waits for a write under way of another record of its group (they share
    /// the counter), and reads once the write is done. Without the coarse stripes the
    /// neighbour's write is not its stripe's, and it reads at once.
    #[test]
    fn a_reader_waits_for_a_write_of_its_group_and_not_for_the_next_group_s() {
        use std::time::Duration;
        let slots = Slots::new(7);
        let coarse = stripe_shift() == COARSE_STRIPE_SHIFT;
        std::thread::scope(|scope| {
            // The next group's write holds no reader of this one.
            let next = writing(slots.at(8));
            assert_eq!(super::super::read_record::<8>(slots.at(3)), [7, 0, 7, 0, 7, 0, 7, 0]);
            drop(next);
            let neighbour = writing(slots.at(0));
            let reader = scope.spawn(|| super::super::read_record::<8>(slots.at(3)));
            std::thread::sleep(Duration::from_millis(50));
            assert_eq!(reader.is_finished(), !coarse);
            drop(neighbour);
            assert_eq!(reader.join().unwrap(), [7, 0, 7, 0, 7, 0, 7, 0]);
        });
    }

    /// vodka e0a93bd's `coarse_copy_retries_torn_records_on_both_sides_of_a_boundary`: a
    /// batched read that met a copy by groups half way through a record, on either side of
    /// a group's end, takes no record half old and half new.
    #[test]
    fn a_copy_by_groups_is_seen_whole_on_both_sides_of_a_boundary() {
        use std::sync::Barrier;
        // (The runs hold one count for a whole group, which covers its records only where
        // the group shares a stripe.)
        if stripe_shift() != COARSE_STRIPE_SHIFT {
            return in_a_run_with("CMAC_DESCRIPTOR_COARSE_STRIPES", "1", "a_copy_by_groups_is_seen_whole_on_both_sides_of_a_boundary");
        }
        for (target, back) in [(7usize, false), (8, true)] {
            let slots = Slots::new(1);
            let base = slots.at(0);
            let overlap = Barrier::new(2);
            std::thread::scope(|scope| {
                scope.spawn(|| {
                    overlap.wait();
                    copy_stripe_runs::<32>(slots.at(6), 4, back, |i, _| {
                        for word in &slots.0[6 + i as usize] {
                            word.store(2, Relaxed);
                        }
                    });
                    overlap.wait();
                });
                let mut attempts = 0;
                let handles = [slots.at(6), slots.at(7), slots.at(8), slots.at(9)];
                let mut out = [std::mem::MaybeUninit::<[u64; 4]>::uninit(); 4];
                super::super::read_records_with(&handles, &mut out, |handle| {
                    let i = ((handle - base) / 32) as usize;
                    if i == target {
                        attempts += 1;
                    }
                    std::array::from_fn(|w| {
                        // Between the record's second and third 64 bits, the first time.
                        if i == target && w == 4 && attempts == 1 {
                            overlap.wait();
                            overlap.wait();
                        }
                        (slots.0[i][w / 2].load(Relaxed) >> (32 * (w % 2))) as u32
                    })
                });
                // (The single pass reads a torn record again itself; the batch leaves it to
                // `read_record`.)
                assert_eq!(attempts, if single_pass() { 2 } else { 1 });
                // SAFETY: every element is written on return.
                let out = out.map(|w| unsafe { w.assume_init() });
                assert_eq!(out[target - 6], [2; 4], "the record met half way is read again, whole");
                assert!(out.iter().all(|&w| w == [1; 4] || w == [2; 4]), "{out:?}");
            });
        }
    }

    /// vodka 7a81222's "four yields within the existing spin budget".
    #[test]
    fn the_read_yield_comes_four_times() {
        let at: Vec<u32> = (0..=super::super::READ_SPINS + 1).filter(|&s| yield_spin(s)).collect();
        assert_eq!(at, [64, 80, 96, 112]);
    }

    /// vodka a597aec's `single_pass_retries_torn_payload_and_rereads_repeated_handles`.
    #[test]
    fn the_single_pass_reads_a_torn_record_again_and_a_repeated_handle_twice() {
        use std::sync::Barrier;
        let slot = Slots::new(1);
        let h = slot.at(0);
        let words = &slot.0[0];
        let overlap = Barrier::new(2);
        let mut out = [std::mem::MaybeUninit::<[u64; 4]>::uninit(); 5];
        std::thread::scope(|scope| {
            scope.spawn(|| {
                overlap.wait();
                {
                    let _guard = writing(h);
                    for word in words {
                        word.store(2, Relaxed);
                    }
                }
                overlap.wait();
            });
            let mut reads = 0;
            read_records_single_pass(
                &[0, h, u64::MAX, h, 0],
                &mut out,
                |&entry| entry,
                |handle| {
                    assert_eq!(handle, h);
                    reads += 1;
                    std::array::from_fn(|w| {
                        if w == 4 && reads == 1 {
                            overlap.wait();
                            overlap.wait();
                        }
                        (words[w / 2].load(Relaxed) >> (32 * (w % 2))) as u32
                    })
                },
                |record| {
                    // After the first whole read, a write that the second occurrence of
                    // the handle has to see.
                    if record == [2; 4] {
                        let _guard = writing(h);
                        for word in words {
                            word.store(3, Relaxed);
                        }
                    }
                    std::mem::MaybeUninit::new(record)
                },
            );
            assert!(reads >= 3);
        });
        // SAFETY: every output, of an absent handle too, is written above.
        assert_eq!(out.map(|v| unsafe { v.assume_init() }), [[0; 4], [2; 4], [0; 4], [3; 4], [0; 4]]);
    }
}
