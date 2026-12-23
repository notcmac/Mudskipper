//! The warm pool, the off-lock decommits and the arena's lifecycle, ported with
//! the code: vodka (skuza-oss/vodka), v0.9.0, commits a288e6c and 105418f over
//! its 0.7.7 pool, crates/larp-gpu/src/pager.rs, GPL-3.0-or-later (2026-12-22).
//! Changed for this tree: the counters' names, the cap with the switch off
//! ([`WARM_CAP_OFF`]), and its block releases, which take whole pages.

use super::*;

/// A pass over a test map without a reclaim: whether it was handed out.
///
/// # Safety
/// As [`alloc_map`], with the allocator the test's own.
unsafe fn alloc_map_locked(t: &Locked, st: &mut State, map: *mut u8) -> bool {
    // SAFETY: by the contract.
    matches!(unsafe { super::super::alloc_map_locked(t, st, map, false) }, Handed::Done)
}
#[test]
fn warm_cap_scales_with_system_commit_headroom() {
    assert_eq!(warm_cap_for_headroom(None), WARM_CAP_NORMAL);
    assert_eq!(warm_cap_for_headroom(Some(16 << 30)), WARM_CAP_NORMAL);
    assert_eq!(warm_cap_for_headroom(Some(HEADROOM_LOW)), WARM_CAP_NORMAL);
    assert_eq!(warm_cap_for_headroom(Some(HEADROOM_LOW - 1)), WARM_CAP_LOW);
    assert_eq!(warm_cap_for_headroom(Some(HEADROOM_CRITICAL)), WARM_CAP_LOW);
    assert_eq!(warm_cap_for_headroom(Some(HEADROOM_CRITICAL - 1)), WARM_CAP_CRITICAL);
    assert_eq!(warm_cap_for_headroom(Some(0)), WARM_CAP_CRITICAL);
}

#[test]
fn warm_pool_reuses_lifo_within_order_and_evicts_oldest_globally() {
    let mut pool = WarmPool::default();
    assert_eq!(pool.bytes, 0);
    pool.push(1, 0, 1);
    pool.push(2, 1, 2);
    pool.push(5, 0, 1);
    assert_eq!(pool.bytes, 4 * PAGE as u64);

    // LIFO within order 0 pops page 5 before page 1.
    assert_eq!(pool.pop_for(0).map(|b| (b.page, b.committed)), Some((5, 1)));
    assert_eq!(pool.bytes, 3 * PAGE as u64);

    // New push at order 2 gets seq 3; global oldest is order 0 (page 1), then order 1 (page 2).
    pool.push(8, 2, 4);
    assert_eq!(pool.bytes, 7 * PAGE as u64);
    let mut pending = Vec::new();
    assert!(pool.evict_oldest(&mut pending));
    assert!(pool.evict_oldest(&mut pending));
    assert_eq!(
        pending.iter().map(|p| (p.page, p.order, p.committed)).collect::<Vec<_>>(),
        vec![(1, Some(0), 1), (2, Some(1), 2)]
    );
    assert_eq!(pool.bytes, 4 * PAGE as u64);

    pool.evict_over(0, &mut pending);
    assert_eq!(pool.bytes, 0);
    assert_eq!(pending.len(), 3);
}

#[test]
fn warm_pool_reuses_real_arena_blocks_and_small_pages_without_commit_churn() {
    let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let _arena = TestArena::open(8, 16 * PAGE as u64);

    let commits0 = FRAME[COMMITS].load(Relaxed);
    let decommits0 = FRAME[DECOMMITS].load(Relaxed);
    let hits0 = FRAME[WARM_HITS].load(Relaxed);
    let misses0 = FRAME[WARM_MISSES].load(Relaxed);
    let committed0 = COMMITTED.load(Relaxed);

    let mut map = resource_map(2, &[2 * PAGE as u64, SLOT as u64]);
    // SAFETY: valid test map header and chunk array.
    assert!(unsafe { alloc_map(map.as_mut_ptr().cast()) });
    let first_block = map[3];
    let first_small = map[6];
    assert_eq!(FRAME[WARM_MISSES].load(Relaxed), misses0 + 2);
    assert_eq!(FRAME[COMMITS].load(Relaxed), commits0 + 2);
    assert_eq!(COMMITTED.load(Relaxed), committed0 + 3 * PAGE as u64);

    // SAFETY: map holds the live allocations from above.
    unsafe { free_map(map.as_mut_ptr().cast()) };
    assert_eq!(FRAME[DECOMMITS].load(Relaxed), decommits0);
    assert_eq!(COMMITTED.load(Relaxed), committed0 + 3 * PAGE as u64);

    // Re-allocating must hit LIFO warm entries with zero commit/decommit syscalls.
    let mut map2 = resource_map(2, &[2 * PAGE as u64, SLOT as u64]);
    // SAFETY: valid test map.
    assert!(unsafe { alloc_map(map2.as_mut_ptr().cast()) });
    assert_eq!(map2[3], first_block);
    assert_eq!(map2[6], first_small);
    assert_eq!(FRAME[WARM_HITS].load(Relaxed), hits0 + 2);
    assert_eq!(FRAME[COMMITS].load(Relaxed), commits0 + 2);
    assert_eq!(FRAME[DECOMMITS].load(Relaxed), decommits0);

    // SAFETY: map2 is live.
    unsafe { free_map(map2.as_mut_ptr().cast()) };
}

#[test]
fn warm_pool_handles_partial_tail_commit_and_shrinking_reuse() {
    let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let _arena = TestArena::open_keeping(false, 8, 16 * PAGE as u64);

    let commits0 = FRAME[COMMITS].load(Relaxed);
    let decommits0 = FRAME[DECOMMITS].load(Relaxed);
    let hits0 = FRAME[WARM_HITS].load(Relaxed);
    let committed0 = COMMITTED.load(Relaxed);

    let mut grow_map = resource_map(1, &[3 * PAGE as u64]);
    // SAFETY: valid test map.
    assert!(unsafe { alloc_map(grow_map.as_mut_ptr().cast()) });
    let base_addr = grow_map[3];
    // SAFETY: live map.
    unsafe { free_map(grow_map.as_mut_ptr().cast()) };
    assert_eq!(COMMITTED.load(Relaxed), committed0 + 3 * PAGE as u64);

    // Growing from 3 pages to 4 pages in order 2 hits warm and commits only the 4th page.
    let mut full_map = resource_map(1, &[4 * PAGE as u64]);
    // SAFETY: valid test map.
    assert!(unsafe { alloc_map(full_map.as_mut_ptr().cast()) });
    assert_eq!(full_map[3], base_addr);
    assert_eq!(FRAME[WARM_HITS].load(Relaxed), hits0 + 1);
    assert_eq!(FRAME[COMMITS].load(Relaxed), commits0 + 2);
    assert_eq!(COMMITTED.load(Relaxed), committed0 + 4 * PAGE as u64);
    // SAFETY: live map.
    unsafe { free_map(full_map.as_mut_ptr().cast()) };

    // Shrinking from 4 pages back to 3 pages in order 2 hits warm and trims the 4th page.
    let mut shrink_map = resource_map(1, &[3 * PAGE as u64]);
    // SAFETY: valid test map.
    assert!(unsafe { alloc_map(shrink_map.as_mut_ptr().cast()) });
    assert_eq!(shrink_map[3], base_addr);
    assert_eq!(FRAME[WARM_HITS].load(Relaxed), hits0 + 2);
    assert_eq!(FRAME[DECOMMITS].load(Relaxed), decommits0 + 1);
    assert_eq!(COMMITTED.load(Relaxed), committed0 + 3 * PAGE as u64);

    // SAFETY: live map.
    unsafe { free_map(shrink_map.as_mut_ptr().cast()) };
    assert_eq!(state().as_ref().expect("open").counted, 0);
}

#[test]
fn warm_pool_evicts_on_critical_headroom_and_drains_on_buddy_miss_and_drop() {
    // The four adjacent pages go back in one call, or in four.
    for (keep, calls) in [(true, 1), (false, 4)] {
        evict_and_drain(keep, calls);
    }
}

fn evict_and_drain(keep: bool, calls: u64) {
    let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let arena = TestArena::open_keeping(keep, 4, 16 * PAGE as u64);
    let committed0 = COMMITTED.load(Relaxed);

    // Fragment all 4 pages with four 1-page warm entries.
    let mut four_ones = resource_map(4, &[PAGE as u64, PAGE as u64, PAGE as u64, PAGE as u64]);
    // SAFETY: valid test map.
    assert!(unsafe { alloc_map(four_ones.as_mut_ptr().cast()) });
    // SAFETY: live map.
    unsafe { free_map(four_ones.as_mut_ptr().cast()) };
    assert_eq!(state().as_ref().expect("open").warm.bytes, 4 * PAGE as u64);

    // Allocating one 4-page block (order 2) stages warm reclaim and retries without refusal.
    let decommits_before_drain = FRAME[DECOMMITS].load(Relaxed);
    let refused_room0 = FRAME[REFUSED_ROOM].load(Relaxed);
    let refused_total0 = REFUSED_TOTAL.load(Relaxed);
    let mut whole = resource_map(1, &[4 * PAGE as u64]);
    // SAFETY: valid test map.
    assert!(unsafe { alloc_map(whole.as_mut_ptr().cast()) });
    assert_eq!(FRAME[DECOMMITS].load(Relaxed), decommits_before_drain + calls);
    assert_eq!(FRAME[REFUSED_ROOM].load(Relaxed), refused_room0);
    assert_eq!(REFUSED_TOTAL.load(Relaxed), refused_total0);
    assert_eq!(state().as_ref().expect("open").warm.bytes, 0);

    // Under critical headroom (< 3 GiB), free_map stages deferred decommit outside locks.
    TEST_HEADROOM.store(HEADROOM_CRITICAL - 1, Relaxed);
    let decommits_before_crit = FRAME[DECOMMITS].load(Relaxed);
    // SAFETY: live map.
    unsafe { free_map(whole.as_mut_ptr().cast()) };
    assert_eq!(FRAME[DECOMMITS].load(Relaxed), decommits_before_crit + 1);
    assert_eq!(COMMITTED.load(Relaxed), committed0);

    // Re-warm under healthy headroom, then verify Drop decommits cleanly before MEM_RELEASE.
    TEST_HEADROOM.store(8 << 30, Relaxed);
    let mut rewarm = resource_map(1, &[2 * PAGE as u64]);
    // SAFETY: valid test map.
    assert!(unsafe { alloc_map(rewarm.as_mut_ptr().cast()) });
    // SAFETY: live map.
    unsafe { free_map(rewarm.as_mut_ptr().cast()) };
    assert_eq!(COMMITTED.load(Relaxed), committed0 + 2 * PAGE as u64);

    drop(arena);
    assert_eq!(COMMITTED.load(Relaxed), committed0);
}

fn query_page_state(addr: usize) -> u32 {
    use windows_sys::Win32::System::Memory::{
        MEMORY_BASIC_INFORMATION, VirtualQuery,
    };
    let mut mbi = std::mem::MaybeUninit::<MEMORY_BASIC_INFORMATION>::uninit();
    // SAFETY: `mbi` is writable for `size_of::<MEMORY_BASIC_INFORMATION>()`.
    let queried = unsafe {
        VirtualQuery(
            addr as *const _,
            mbi.as_mut_ptr(),
            std::mem::size_of::<MEMORY_BASIC_INFORMATION>(),
        )
    };
    assert_ne!(queried, 0, "VirtualQuery failed");
    // SAFETY: initialized by `VirtualQuery`.
    unsafe { mbi.assume_init() }.State
}

#[test]
fn shrinking_reuse_rollback_absorbs_pending_tail_and_success_trims_outside_locks() {
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE};

    let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let _arena = TestArena::open_keeping(false, 8, 16 * PAGE as u64);
    let committed0 = COMMITTED.load(Relaxed);

    let mut four = resource_map(1, &[4 * PAGE as u64]);
    // SAFETY: valid test map.
    assert!(unsafe { alloc_map(four.as_mut_ptr().cast()) });
    let base_addr = four[3] as usize;
    // SAFETY: live map.
    unsafe { free_map(four.as_mut_ptr().cast()) };

    // Map fails on second chunk after chunk 0 shrinks 4->3; rollback must absorb the tail.
    let decommits0 = FRAME[DECOMMITS].load(Relaxed);
    let mut fail_after_shrink = resource_map(2, &[3 * PAGE as u64, 10 * PAGE as u64]);
    // SAFETY: valid test map.
    assert!(!unsafe { alloc_map(fail_after_shrink.as_mut_ptr().cast()) });
    assert_eq!(FRAME[DECOMMITS].load(Relaxed), decommits0);
    assert_eq!(COMMITTED.load(Relaxed), committed0 + 4 * PAGE as u64);
    assert_eq!(state().as_ref().expect("open").warm.bytes, 4 * PAGE as u64);

    // Successful shrinking reuse trims the 4th page outside locks before returning.
    let mut three = resource_map(1, &[3 * PAGE as u64]);
    // SAFETY: valid test map.
    assert!(unsafe { alloc_map(three.as_mut_ptr().cast()) });
    assert_eq!(three[3] as usize, base_addr);
    assert_eq!(FRAME[DECOMMITS].load(Relaxed), decommits0 + 1);
    assert_eq!(COMMITTED.load(Relaxed), committed0 + 3 * PAGE as u64);
    for p in 0..3 {
        assert_eq!(query_page_state(base_addr + p * PAGE), MEM_COMMIT);
    }
    assert_eq!(query_page_state(base_addr + 3 * PAGE), MEM_RESERVE);

    // SAFETY: live map.
    unsafe { free_map(three.as_mut_ptr().cast()) };
}

#[test]
fn kept_pool_grows_only_with_spare_commit_and_physical_memory() {
    const GB: u64 = 1 << 30;
    let warm_cap_for = |keep, headroom| warm_cap_for(keep, Some(32 * GB), headroom);
    // Switched off, physical memory and a large page file change nothing.
    for (commit, physical, cap) in [
        (40, 30, WARM_CAP_OFF), (6, 1, WARM_CAP_OFF), (5, 30, WARM_CAP_LOW), (2, 30, WARM_CAP_CRITICAL),
    ] {
        assert_eq!(warm_cap_for(false, Some((commit * GB, physical * GB))), cap);
    }
    // Without 8 GB to spare the caps stay the same, page file or not.
    for (commit, physical, cap) in [
        (40, 8, WARM_CAP_NORMAL), (40, 2, WARM_CAP_NORMAL), (8, 30, WARM_CAP_NORMAL), (5, 5, WARM_CAP_LOW),
        (5, 30, WARM_CAP_LOW), (2, 30, WARM_CAP_CRITICAL),
    ] {
        assert_eq!(warm_cap_for(true, Some((commit * GB, physical * GB))), cap, "{commit} {physical}");
    }
    assert_eq!(warm_cap_for(true, None), WARM_CAP_NORMAL);
    // A quarter of what both have to spare, whole pages, up to the most.
    assert_eq!(warm_cap_for(true, Some((40 * GB, 10 * GB))), GB);
    assert_eq!(warm_cap_for(true, Some((10 * GB, 40 * GB))), GB);
    assert_eq!(warm_cap_for(true, Some((10 * GB + 5, 40 * GB))) % PAGE as u64, 0);
    assert_eq!(warm_cap_for(true, Some((90 * GB, 80 * GB))), WARM_CAP_KEEP);
}

#[test]
fn hosts_up_to_16_gib_never_keep_more_than_before_however_much_is_free() {
    const GB: u64 = 1 << 30;
    let expanded = warm_cap_for(true, Some(16 * GB + 1), Some((40 * GB, 10 * GB)));
    assert_eq!(expanded, GB);
    for installed in [None, Some(0), Some(8 * GB), Some(16 * GB - 1), Some(16 * GB)] {
        for (commit, physical) in [(40, 16), (40, 10), (16, 12), (6, 6), (5, 5), (3, 10), (2, 16), (0, 0)] {
            let headroom = Some((commit * GB, physical * GB));
            let before = warm_cap_for_headroom(headroom.map(|(commit, _)| commit));
            assert!([WARM_CAP_NORMAL, WARM_CAP_LOW, WARM_CAP_CRITICAL].contains(&before));
            assert_eq!(warm_cap_for(true, installed, headroom), before, "{installed:?} {commit} {physical}");
        }
        assert_eq!(warm_cap_for(true, installed, None), WARM_CAP_NORMAL);
    }
    // Just over it the pool still needs the headroom.
    assert_eq!(warm_cap_for(true, Some(16 * GB + 1), Some((40 * GB, 8 * GB))), WARM_CAP_NORMAL);
    assert_eq!(warm_cap_for(false, Some(64 * GB), Some((90 * GB, 50 * GB))), WARM_CAP_OFF);
    assert!(installed_memory().is_some_and(|bytes| bytes > 0));
}

#[test]
fn best_fit_prefers_the_shortest_cover_then_the_longest_prefix() {
    let mut pool = WarmPool::default();
    for (page, committed) in [(0, 8), (8, 6), (16, 5), (24, 6)] {
        pool.push(page, 3, committed);
    }
    let mut take = |needed| pool.pop_fitting(3, needed).map(|b| (b.page, b.committed));
    assert_eq!(take(6), Some((24, 6)), "the newest exact fit");
    assert_eq!(take(6), Some((8, 6)));
    assert_eq!(take(7), Some((0, 8)));
    assert_eq!(take(7), Some((16, 5)), "the least to commit");
    assert_eq!(take(5), None);
    assert_eq!(pool.bytes, 0);
    // An older exact fit past the scan is not looked for.
    pool.push(0, 3, 5);
    for i in 1..=FIT_SCAN as u32 {
        pool.push(8 * i, 3, 8);
    }
    assert_eq!(pool.pop_fitting(3, 5).map(|b| b.page), Some(8 * FIT_SCAN as u32));
}

#[test]
fn recycled_blocks_of_changing_length_make_no_system_calls_only_while_kept() {
    let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    const ROUNDS: u64 = 32;
    for (keep, calls) in [(true, 0), (false, ROUNDS)] {
        let arena = TestArena::open_keeping(keep, 4, 4 * PAGE as u64);
        let committed0 = COMMITTED.load(Relaxed);
        let mut four = single_virtual_map(4 * PAGE as u64);
        let mut three = single_virtual_map(3 * PAGE as u64);
        // SAFETY: single-chunk maps in the test arena, written while live.
        unsafe {
            assert!(alloc_map(four.as_mut_ptr()));
            free_map(four.as_mut_ptr());
            let before = [COMMITS, DECOMMITS].map(|i| FRAME[i].load(Relaxed));
            for _ in 0..ROUNDS {
                assert!(alloc_map(three.as_mut_ptr()));
                assert_eq!(map_dest(&three), arena.base);
                // The title pays for its chunk, kept tail or not.
                assert_eq!(TEST_USED.load(Relaxed), 3 * PAGE as u64);
                let pages = if keep { 4 } else { 3 };
                assert_eq!(COMMITTED.load(Relaxed), committed0 + pages * PAGE as u64);
                free_map(three.as_mut_ptr());
                assert!(alloc_map(four.as_mut_ptr()));
                assert_eq!(map_dest(&four), arena.base);
                std::ptr::write_bytes(arena.base as *mut u8, 0x5a, 4 * PAGE);
                free_map(four.as_mut_ptr());
            }
            let after = [COMMITS, DECOMMITS].map(|i| FRAME[i].load(Relaxed));
            assert_eq!([after[0] - before[0], after[1] - before[1]], [calls; 2], "keep {keep}");
        }
        assert_eq!(state().as_ref().unwrap().tail_bytes, 0);
        assert_eq!(TEST_USED.load(Relaxed), 0);
        drop(arena);
        assert_eq!(COMMITTED.load(Relaxed), committed0);
    }
}

#[test]
fn pressure_gives_back_kept_tails_and_blocks_but_never_the_live_prefix() {
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE};
    let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    for sweep in [false, true] {
        let arena = TestArena::open(16, 16 * PAGE as u64);
        let committed0 = COMMITTED.load(Relaxed);
        let mut four = single_virtual_map(4 * PAGE as u64);
        let mut three = single_virtual_map(3 * PAGE as u64);
        let mut idle = single_virtual_map(2 * PAGE as u64);
        let mut slot = single_virtual_map(1);
        // SAFETY: single-chunk maps in the test arena.
        unsafe {
            assert!(alloc_map(four.as_mut_ptr()));
            free_map(four.as_mut_ptr());
            assert!(alloc_map(three.as_mut_ptr()));
            assert!(alloc_map(idle.as_mut_ptr()));
            free_map(idle.as_mut_ptr());
        }
        let tail = map_dest(&three) + 3 * PAGE;
        assert_eq!(query_page_state(tail), MEM_COMMIT);
        assert_eq!(COMMITTED.load(Relaxed), committed0 + 6 * PAGE as u64);
        TEST_HEADROOM.store(HEADROOM_CRITICAL - 1, Relaxed);
        let live = if sweep {
            // The once-a-second sweep under low memory.
            reclaim_kept();
            3
        } else {
            // The next hand-out, before anything is freed.
            assert!(unsafe { alloc_map(slot.as_mut_ptr()) });
            4
        };
        {
            let g = state();
            let st = g.as_ref().unwrap();
            assert_eq!((st.warm.bytes, st.tail_bytes, st.pending_decommits.len()), (0, 0, 0));
        }
        assert_eq!(query_page_state(tail), MEM_RESERVE);
        assert_eq!(query_page_state(map_dest(&idle)), MEM_RESERVE);
        for page in 0..3 {
            assert_eq!(query_page_state(map_dest(&three) + page * PAGE), MEM_COMMIT);
        }
        assert_eq!(COMMITTED.load(Relaxed), committed0 + live * PAGE as u64);
        // SAFETY: live maps of the test arena.
        unsafe {
            free_map(three.as_mut_ptr());
            if !sweep {
                free_map(slot.as_mut_ptr());
            }
            assert!(alloc_map(four.as_mut_ptr()));
            free_map(four.as_mut_ptr());
        }
        assert_eq!(COMMITTED.load(Relaxed), committed0);
        drop(arena);
    }
}

#[test]
fn a_tail_freed_during_its_pressure_trim_waits_for_it() {
    let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let arena = TestArena::open(4, 4 * PAGE as u64);
    let committed0 = COMMITTED.load(Relaxed);
    let mut four = single_virtual_map(4 * PAGE as u64);
    let mut three = single_virtual_map(3 * PAGE as u64);
    for fail in [false, true] {
        // SAFETY: single-chunk maps in the test arena.
        unsafe {
            assert!(alloc_map(four.as_mut_ptr()));
            free_map(four.as_mut_ptr());
            assert!(alloc_map(three.as_mut_ptr()));
            let batch = {
                let mut g = state();
                let st = g.as_mut().unwrap();
                assert_eq!(st.tail_bytes, PAGE as u64);
                st.trim_tails(0, usize::MAX);
                st.take_pending()
            };
            free_map(three.as_mut_ptr());
            assert!(!alloc_map(four.as_mut_ptr()), "the tail is still being given back");
            FAIL_DECOMMIT.store(fail, Relaxed);
            finish_decommits(batch);
            assert_eq!(COMMITTED.load(Relaxed), committed0 + if fail { 4 } else { 3 } * PAGE as u64);
            assert!(alloc_map(four.as_mut_ptr()));
            assert_eq!(map_dest(&four), arena.base);
            free_map(four.as_mut_ptr());
        }
    }
    drop(arena);
    assert_eq!(COMMITTED.load(Relaxed), committed0);
}

#[test]
fn teardown_waits_for_a_trim_in_flight_and_leaves_its_tail_to_it() {
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE};
    let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    for fail in [false, true] {
        let arena = TestArena::open(8, 8 * PAGE as u64);
        let base = arena.base;
        let committed0 = COMMITTED.load(Relaxed);
        let mut four = single_virtual_map(4 * PAGE as u64);
        let mut three = single_virtual_map(3 * PAGE as u64);
        let mut beside = four;
        // SAFETY: single-chunk maps in the test arena.
        let batch = unsafe {
            assert!(alloc_map(four.as_mut_ptr()));
            assert!(alloc_map(beside.as_mut_ptr()));
            free_map(four.as_mut_ptr());
            assert!(alloc_map(three.as_mut_ptr()));
            assert_eq!((map_dest(&three), map_dest(&beside)), (base, base + 4 * PAGE));
            let batch = {
                let mut g = state();
                let st = g.as_mut().unwrap();
                st.trim_tails(0, usize::MAX);
                st.take_pending().unwrap()
            };
            // The prefix waits for its tail, beside a warm block that
            // would make one run with the whole of the first.
            free_map(three.as_mut_ptr());
            free_map(beside.as_mut_ptr());
            batch
        };
        assert_eq!(state().as_ref().unwrap().trimming.len(), 1);
        let decommits = FRAME[DECOMMITS].load(Relaxed);
        let worker = std::thread::spawn(clear_arena);
        let deadline = std::time::Instant::now() + WAIT_READY_TIMEOUT;
        while state().is_some() {
            assert!(std::time::Instant::now() < deadline);
            std::thread::yield_now();
        }
        // Nothing goes back while the other thread owns the tail.
        assert!(!worker.is_finished());
        assert_eq!(FRAME[DECOMMITS].load(Relaxed), decommits);
        for page in 0..8 {
            assert_eq!(query_page_state(base + page * PAGE), MEM_COMMIT);
        }
        FAIL_DECOMMIT.store(fail, Relaxed);
        finish_decommits(Some(batch));
        worker.join().unwrap();

        let tail = base + 3 * PAGE;
        let left = if fail { MEM_COMMIT } else { MEM_RESERVE };
        for page in 0..8 {
            let expected = if page == 3 { left } else { MEM_RESERVE };
            assert_eq!(query_page_state(base + page * PAGE), expected, "page {page}, fail {fail}");
        }
        assert_eq!(RETIRED_PAGES.lock().unwrap().contains(&tail), fail);
        assert_eq!(COMMITTED.load(Relaxed), committed0 + u64::from(fail) * PAGE as u64);
        // An arena opened there takes a tail left committed over.
        open(base, 8 * PAGE);
        // SAFETY: as above.
        unsafe {
            assert!(alloc_map(four.as_mut_ptr()));
            assert!(alloc_map(beside.as_mut_ptr()));
            assert_eq!(COMMITTED.load(Relaxed), committed0 + 8 * PAGE as u64);
            free_map(four.as_mut_ptr());
            free_map(beside.as_mut_ptr());
        }
        drop(arena);
        assert_eq!(COMMITTED.load(Relaxed), committed0);
        assert!(!RETIRED_PAGES.lock().unwrap().contains(&tail));
    }
}

#[test]
fn kept_tails_stay_within_their_share_of_the_cap() {
    with_map_pool(64 * PAGE as u64, 64, |t, st| {
        st.warm_cap = 32 * PAGE as u64;
        let mut full: Vec<_> = (0..8).map(|_| resource_map(1, &[4 * PAGE as u64])).collect();
        // SAFETY: live single-chunk maps in an isolated pool.
        unsafe {
            for map in &mut full {
                assert!(alloc_map_locked(t, st, map.as_mut_ptr().cast()));
            }
            for map in &full {
                st.unblock(map[3] as usize, 4 * PAGE as u64, Kind::Cpu, "a test").unwrap();
                t.release_used(4 * PAGE as u64);
            }
            for _ in 0..8 {
                assert!(alloc_map_locked(t, st, resource_map(1, &[3 * PAGE as u64]).as_mut_ptr().cast()));
            }
        }
        // The share holds all eight tails, and none of them once it halves.
        assert_eq!(st.tail_bytes, 8 * PAGE as u64);
        assert!(st.pending_decommits.is_empty());
        st.enforce_cap(16 * PAGE as u64);
        assert_eq!(st.tail_bytes, 4 * PAGE as u64);
        assert_eq!(st.pending_decommits.len(), 4);
        assert!(st.pending_decommits.iter().all(|p| p.order.is_none() && p.committed == 1));
    });
}

#[test]
fn a_full_arena_gives_back_only_the_blocks_in_the_way() {
    let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    for (keep, warm) in [(true, 5), (false, 0)] {
        let _arena = TestArena::open_keeping(keep, 8, 8 * PAGE as u64);
        let mut ones: Vec<_> = (0..8).map(|_| single_virtual_map(PAGE as u64)).collect();
        let mut two = single_virtual_map(2 * PAGE as u64);
        // SAFETY: single-chunk maps in the test arena.
        unsafe {
            for map in &mut ones {
                assert!(alloc_map(map.as_mut_ptr()));
            }
            // Page 0 stays live, so its neighbour cannot make room.
            for map in &mut ones[1..] {
                free_map(map.as_mut_ptr());
            }
            let refused = REFUSED_TOTAL.load(Relaxed);
            let decommits = FRAME[DECOMMITS].load(Relaxed);
            assert!(alloc_map(two.as_mut_ptr()));
            assert_eq!(REFUSED_TOTAL.load(Relaxed), refused);
            assert_eq!(FRAME[DECOMMITS].load(Relaxed) - decommits, if keep { 1 } else { 7 });
            assert_eq!(state().as_ref().unwrap().warm.bytes, warm * PAGE as u64);
            free_map(two.as_mut_ptr());
            free_map(ones[0].as_mut_ptr());
        }
    }
}

#[test]
fn room_is_made_around_live_blocks_and_beside_free_pages() {
    with_map_pool(64 * PAGE as u64, 16, |_, st| {
        // Window 0..4 holds a live page, 4..8 is warm with more committed,
        // 8..12 is warm and free, and 12..16 is free.
        let live = st.buddy.take(0).unwrap();
        assert_eq!(live, 0);
        st.buddy = Buddy::new(16, [0, 1, 2, 3, 4, 5, 6, 7, 8, 9].into_iter());
        st.warm.push(2, 1, 2);
        st.warm.push(4, 2, 3);
        st.warm.push(8, 1, 1);
        assert!(st.reclaim_window(2));
        let pending: Vec<_> = st.pending_decommits.drain(..).map(|p| (p.page, p.order, p.committed)).collect();
        assert_eq!(pending, [(8, Some(1), 1)]);
        assert_eq!(st.warm.bytes, 5 * PAGE as u64);
        // Only a larger warm block covers this one.
        assert!(st.reclaim_window(1));
        assert_eq!(st.pending_decommits.len(), 1);
        // No window of eight pages is free of owners.
        st.warm = WarmPool::default();
        st.pending_decommits.clear();
        st.warm.push(2, 1, 2);
        assert!(!st.reclaim_window(3));
        assert!(st.pending_decommits.is_empty());
        st.warm = WarmPool::default();
    });
}

#[test]
fn adjacent_decommits_share_a_call_and_a_refused_run_is_retried_by_block() {
    let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    for (fail, calls) in [(false, 2), (true, 4)] {
        let arena = TestArena::open(16, 16 * PAGE as u64);
        let committed0 = COMMITTED.load(Relaxed);
        let item = |page, order, committed| PendingDecommit { page, order, committed };
        // Two whole blocks with uncommitted ends, a tail beside them, and
        // one block apart.
        let mut items = [item(12, Some(1), 2), item(4, Some(2), 3), item(0, Some(2), 3), item(8, None, 1)];
        {
            let g = state();
            let st = g.as_ref().unwrap();
            for i in &items {
                assert!(st.commit(i.page, i.committed));
            }
        }
        let decommits = FRAME[DECOMMITS].load(Relaxed);
        FAIL_DECOMMIT.store(fail, Relaxed);
        decommit_items(arena.base, &mut items);
        assert!(items.iter().all(|i| i.committed == 0));
        assert_eq!(FRAME[DECOMMITS].load(Relaxed) - decommits, calls);
        assert_eq!(COMMITTED.load(Relaxed), committed0);
        for page in 0..16 {
            assert_eq!(query_page_state(arena.base + page * PAGE), windows_sys::Win32::System::Memory::MEM_RESERVE);
        }
    }
}

#[test]
fn churn_under_changing_headroom_never_overlaps_or_miscounts() {
    let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    for keep in [true, false] {
        let arena = TestArena::open_keeping(keep, 64, 48 * PAGE as u64);
        let committed0 = COMMITTED.load(Relaxed);
        let mut live: Vec<([u8; 40], usize, u8)> = Vec::new();
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut random = |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        for round in 0..4000u64 {
            match random(64) {
                0 => TEST_HEADROOM.store(HEADROOM_CRITICAL - 1, Relaxed),
                1 => reclaim_kept(),
                2 => FAIL_DECOMMIT.store(true, Relaxed),
                _ => TEST_HEADROOM.store(8 << 30, Relaxed),
            }
            if random(2) == 0 {
                let pages = 1 + random(9) as usize;
                let mut map = single_virtual_map((pages * PAGE) as u64);
                // SAFETY: a valid map; what it gets is this test's to write.
                unsafe {
                    if alloc_map(map.as_mut_ptr()) {
                        for page in 0..pages {
                            ((map_dest(&map) + page * PAGE) as *mut u8).write(round as u8);
                        }
                        live.push((map, pages, round as u8));
                    }
                }
            } else if !live.is_empty() {
                let (mut map, pages, tag) = live.swap_remove(random(live.len() as u64) as usize);
                // SAFETY: the map is live, so each page is committed and its own.
                unsafe {
                    for page in 0..pages {
                        assert_eq!(((map_dest(&map) + page * PAGE) as *const u8).read(), tag);
                    }
                    free_map(map.as_mut_ptr());
                }
            }
            let g = state();
            let st = g.as_ref().unwrap();
            let owned: u32 = st.blocks.values().map(|b| b.committed + b.tail).sum();
            let pending: u32 = st.pending_decommits.iter().map(|p| p.committed).sum();
            let tails: u32 = st.blocks.values().map(|b| b.tail).sum();
            assert_eq!(st.tail_bytes, u64::from(tails) * PAGE as u64);
            assert!(keep || tails == 0);
            assert_eq!(
                COMMITTED.load(Relaxed) - committed0,
                u64::from(owned + pending) * PAGE as u64 + st.warm.bytes
            );
            assert_eq!(st.counted, TEST_USED.load(Relaxed));
        }
        for (mut map, ..) in live {
            // SAFETY: the remaining live maps.
            unsafe { free_map(map.as_mut_ptr()) };
        }
        FAIL_DECOMMIT.store(false, Relaxed);
        drop(arena);
        assert_eq!(COMMITTED.load(Relaxed), committed0);
    }
}

#[test]
fn storage_destination_stays_committed_and_unavailable_until_write_finishes() {
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE};
    let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let arena = TestArena::open(1, PAGE as u64);
    TEST_HEADROOM.store(0, Relaxed);
    let mut map = single_virtual_map(SLOT as u64);
    assert!(unsafe { alloc_map(map.as_mut_ptr()) });
    TEST_WRITING.store(arena.base + SLOT - 1, Relaxed);
    unsafe { free_map(map.as_mut_ptr()) };
    reclaim_kept();
    assert!(!unsafe { alloc_map(map.as_mut_ptr()) });
    assert_eq!(query_page_state(arena.base), MEM_COMMIT);
    assert_eq!(TEST_USED.load(Relaxed), 0);
    TEST_WRITING.store(0, Relaxed);
    assert!(unsafe { alloc_map(map.as_mut_ptr()) });
    assert_eq!(map_dest(&map), arena.base);
    unsafe { free_map(map.as_mut_ptr()) };
    assert_eq!(query_page_state(arena.base), MEM_RESERVE);
}

#[test]
fn reopening_same_base_preserves_a_storage_destination() {
    use windows_sys::Win32::System::Memory::MEM_COMMIT;
    let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let arena = TestArena::open(2, 2 * PAGE as u64);
    let committed0 = COMMITTED.load(Relaxed);
    let mut first = single_virtual_map(PAGE as u64);
    assert!(unsafe { alloc_map(first.as_mut_ptr()) });
    TEST_WRITING.store(arena.base + SLOT, Relaxed);
    unsafe { free_map(first.as_mut_ptr()) };

    open(arena.base, 2 * PAGE);
    let mut second = single_virtual_map(PAGE as u64);
    assert!(unsafe { alloc_map(second.as_mut_ptr()) });
    assert_eq!(map_dest(&second), arena.base + PAGE);
    assert!(!unsafe { alloc_map(first.as_mut_ptr()) });
    assert_eq!(query_page_state(arena.base), MEM_COMMIT);
    TEST_WRITING.store(0, Relaxed);
    assert!(unsafe { alloc_map(first.as_mut_ptr()) });
    assert_eq!(map_dest(&first), arena.base);
    assert_eq!(COMMITTED.load(Relaxed), committed0 + 2 * PAGE as u64);
    unsafe {
        free_map(first.as_mut_ptr());
        free_map(second.as_mut_ptr());
    }
    drop(arena);
    assert_eq!(COMMITTED.load(Relaxed), committed0);
}

#[test]
fn shifted_reopen_after_clear_keeps_only_overlapping_storage_pages() {
    let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let arena = TestArena::open(4, 4 * PAGE as u64);
    let committed0 = COMMITTED.load(Relaxed);
    let mut block = single_virtual_map(4 * PAGE as u64);
    assert!(unsafe { alloc_map(block.as_mut_ptr()) });
    TEST_WRITING.store(arena.base + 2 * PAGE + SLOT, Relaxed);
    unsafe { free_map(block.as_mut_ptr()) };
    clear_arena();
    open(arena.base + PAGE, 2 * PAGE);
    reclaim_kept();
    assert_eq!(COMMITTED.load(Relaxed), committed0 + 3 * PAGE as u64);
    let mut one = single_virtual_map(PAGE as u64);
    assert!(unsafe { alloc_map(one.as_mut_ptr()) });
    assert_eq!(map_dest(&one), arena.base + PAGE);
    let mut other = single_virtual_map(PAGE as u64);
    assert!(!unsafe { alloc_map(other.as_mut_ptr()) });
    unsafe { free_map(one.as_mut_ptr()) };

    open(arena.base, 4 * PAGE);
    assert!(!unsafe { alloc_map(block.as_mut_ptr()) });
    TEST_WRITING.store(0, Relaxed);
    assert!(unsafe { alloc_map(block.as_mut_ptr()) });
    assert_eq!(COMMITTED.load(Relaxed), committed0 + 4 * PAGE as u64);
    unsafe { free_map(block.as_mut_ptr()) };
    drop(arena);
    assert_eq!(COMMITTED.load(Relaxed), committed0);
}

#[test]
fn failed_decommits_keep_whole_blocks_and_shrinking_tails_until_retry() {
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE};
    let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let arena = TestArena::open_keeping(false, 4, 4 * PAGE as u64);
    let committed0 = COMMITTED.load(Relaxed);
    let mut four = single_virtual_map(4 * PAGE as u64);
    assert!(unsafe { alloc_map(four.as_mut_ptr()) });
    unsafe { free_map(four.as_mut_ptr()) };
    let mut three = single_virtual_map(3 * PAGE as u64);
    FAIL_DECOMMIT.store(true, Relaxed);
    assert!(unsafe { alloc_map(three.as_mut_ptr()) });
    let tail = arena.base + 3 * PAGE;
    assert_eq!(query_page_state(tail), MEM_COMMIT);
    assert_eq!(COMMITTED.load(Relaxed), committed0 + 4 * PAGE as u64);
    reclaim_kept();
    assert_eq!(query_page_state(tail), MEM_RESERVE);
    assert_eq!(query_page_state(arena.base), MEM_COMMIT);
    assert_eq!(COMMITTED.load(Relaxed), committed0 + 3 * PAGE as u64);

    TEST_HEADROOM.store(0, Relaxed);
    FAIL_DECOMMIT.store(true, Relaxed);
    unsafe { free_map(three.as_mut_ptr()) };
    assert_eq!(query_page_state(arena.base), MEM_COMMIT);
    assert_eq!(COMMITTED.load(Relaxed), committed0 + 3 * PAGE as u64);
    assert!(state().as_ref().unwrap().buddy.free.iter().all(BTreeSet::is_empty));
    assert!(unsafe { alloc_map(four.as_mut_ptr()) });
    assert_eq!(COMMITTED.load(Relaxed), committed0 + 4 * PAGE as u64);
    unsafe { free_map(four.as_mut_ptr()) };
    assert_eq!(COMMITTED.load(Relaxed), committed0);
}

#[test]
fn a_free_during_a_tail_retry_cannot_race_growing_reuse() {
    let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let arena = TestArena::open_keeping(false, 4, 4 * PAGE as u64);
    let committed0 = COMMITTED.load(Relaxed);
    let mut four = single_virtual_map(4 * PAGE as u64);
    let mut three = single_virtual_map(3 * PAGE as u64);
    for fail_retry in [false, true] {
        assert!(unsafe { alloc_map(four.as_mut_ptr()) });
        unsafe { free_map(four.as_mut_ptr()) };
        FAIL_DECOMMIT.store(true, Relaxed);
        assert!(unsafe { alloc_map(three.as_mut_ptr()) });
        // Pause the retry after releasing STATE, before VirtualFree.
        let retry = state().as_mut().unwrap().take_pending().unwrap();
        unsafe { free_map(three.as_mut_ptr()) };
        assert!(!unsafe { alloc_map(four.as_mut_ptr()) });
        FAIL_DECOMMIT.store(fail_retry, Relaxed);
        finish_decommits(Some(retry));
        let pages = if fail_retry { 4 } else { 3 };
        assert_eq!(COMMITTED.load(Relaxed), committed0 + pages * PAGE as u64);
        assert!(unsafe { alloc_map(four.as_mut_ptr()) });
        assert_eq!(map_dest(&four), arena.base);
        assert_eq!(COMMITTED.load(Relaxed), committed0 + 4 * PAGE as u64);
        unsafe { free_map(four.as_mut_ptr()) };
        reclaim_kept();
        assert_eq!(COMMITTED.load(Relaxed), committed0);
    }
}

#[test]
fn tail_retry_return_evicts_from_an_already_full_warm_pool() {
    let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let _arena = TestArena::open_keeping(false, 8, 8 * PAGE as u64);
    let committed0 = COMMITTED.load(Relaxed);
    let cap = 4 * PAGE as u64;
    for fail_retry in [false, true] {
        let mut other = single_virtual_map(cap);
        let mut four = single_virtual_map(cap);
        let mut three = single_virtual_map(3 * PAGE as u64);
        assert!(unsafe { alloc_map(other.as_mut_ptr()) });
        assert!(unsafe { alloc_map(four.as_mut_ptr()) });
        unsafe { free_map(four.as_mut_ptr()) };
        FAIL_DECOMMIT.store(true, Relaxed);
        assert!(unsafe { alloc_map(three.as_mut_ptr()) });
        let retry = state().as_mut().unwrap().take_pending().unwrap();
        unsafe {
            free_map(three.as_mut_ptr());
            free_map(other.as_mut_ptr());
        }
        // Model a cap of one block without committing a production-size pool.
        state().as_mut().unwrap().warm_cap = cap;
        FAIL_DECOMMIT.store(fail_retry, Relaxed);
        finish_decommits(Some(retry));
        {
            let g = state();
            let st = g.as_ref().unwrap();
            assert_eq!(st.warm.bytes, if fail_retry { cap } else { 3 * PAGE as u64 });
            assert_eq!(st.pending_decommits.len(), 1);
            let evicted = &st.pending_decommits[0];
            assert_eq!(st.address(evicted.page), map_dest(&other));
            assert_eq!((evicted.order, evicted.committed), (Some(2), 4));
        }
        reclaim_kept();
        assert_eq!(COMMITTED.load(Relaxed), committed0);
    }
}

#[test]
fn critical_headroom_with_completed_resting_block_preserves_matching_warm_block() {
    let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let _arena = TestArena::open(8, 16 * PAGE as u64);
    let committed0 = COMMITTED.load(Relaxed);

    // Warm one matching 2-page block and commit a separate 1-page block to rest in `resting`.
    let mut setup = resource_map(2, &[2 * PAGE as u64, PAGE as u64]);
    // SAFETY: valid test map.
    assert!(unsafe { alloc_map(setup.as_mut_ptr().cast()) });
    let warm_addr = setup[3] as usize;
    // Hold an interior destination of the second block across free.
    TEST_WRITING.store(setup[6] as usize + SLOT, Relaxed);
    unsafe { free_map(setup.as_mut_ptr().cast()) };
    {
        let g = state();
        let st = g.as_ref().unwrap();
        assert_eq!(st.resting.len(), 1);
        assert_eq!(st.warm.bytes, 2 * PAGE as u64);
    }
    TEST_WRITING.store(0, Relaxed);
    TEST_HEADROOM.store(HEADROOM_CRITICAL - 1, Relaxed);
    let hits0 = FRAME[WARM_HITS].load(Relaxed);
    let commits0 = FRAME[COMMITS].load(Relaxed);
    let decommits0 = FRAME[DECOMMITS].load(Relaxed);
    let mut req = resource_map(1, &[2 * PAGE as u64]);
    // SAFETY: valid test map.
    assert!(unsafe { alloc_map(req.as_mut_ptr().cast()) });
    assert_eq!(req[3] as usize, warm_addr);
    assert_eq!(FRAME[WARM_HITS].load(Relaxed), hits0 + 1);
    assert_eq!(FRAME[COMMITS].load(Relaxed), commits0);
    assert_eq!(FRAME[DECOMMITS].load(Relaxed), decommits0 + 1);
    assert_eq!(state().as_ref().expect("open").warm.bytes, 0);
    assert_eq!(COMMITTED.load(Relaxed), committed0 + 2 * PAGE as u64);

    // SAFETY: live map.
    unsafe { free_map(req.as_mut_ptr().cast()) };
}

#[test]
fn warm_reuse_by_earlier_chunk_reclaims_for_buddy_coalescing_without_refusal() {
    let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let arena = TestArena::open(4, 16 * PAGE as u64);

    // Allocate four 1-page blocks cleanly at pages 0, 1, 2, 3.
    let mut p0 = resource_map(1, &[PAGE as u64]);
    let mut p1 = resource_map(1, &[PAGE as u64]);
    let mut p2 = resource_map(1, &[PAGE as u64]);
    let mut p3 = resource_map(1, &[PAGE as u64]);
    // SAFETY: valid test maps.
    assert!(unsafe { alloc_map(p0.as_mut_ptr().cast()) });
    assert!(unsafe { alloc_map(p1.as_mut_ptr().cast()) });
    assert!(unsafe { alloc_map(p2.as_mut_ptr().cast()) });
    assert!(unsafe { alloc_map(p3.as_mut_ptr().cast()) });

    // Free pages 0 and 3 under critical headroom so buddy owns them; keep page 1 live.
    TEST_HEADROOM.store(HEADROOM_CRITICAL - 1, Relaxed);
    // SAFETY: live maps.
    unsafe {
        free_map(p0.as_mut_ptr().cast());
        free_map(p3.as_mut_ptr().cast());
    }
    // Free page 2 under healthy headroom so only page 2 sits warm.
    TEST_HEADROOM.store(8 << 30, Relaxed);
    // SAFETY: live map.
    unsafe { free_map(p2.as_mut_ptr().cast()) };
    assert_eq!(state().as_ref().expect("open").warm.bytes, PAGE as u64);

    // Request [1, 2]: chunk 0 consumes warm page 2, blocking [2, 3] coalescing unless rolled
    // back, drained, and retried with zero refusal counter bumps.
    let decommits0 = FRAME[DECOMMITS].load(Relaxed);
    let refused_room0 = FRAME[REFUSED_ROOM].load(Relaxed);
    let refused_maps0 = FRAME[REFUSED_MAPS].load(Relaxed);
    let refused_total0 = REFUSED_TOTAL.load(Relaxed);

    let mut req = resource_map(2, &[PAGE as u64, 2 * PAGE as u64]);
    // SAFETY: valid test map.
    assert!(unsafe { alloc_map(req.as_mut_ptr().cast()) });
    assert_eq!(req[3] as usize, arena.base);
    let pair_addr = req[6] as usize;
    assert_eq!(pair_addr, arena.base + 2 * PAGE);
    assert_eq!(FRAME[DECOMMITS].load(Relaxed), decommits0 + 1);
    assert_eq!(FRAME[REFUSED_ROOM].load(Relaxed), refused_room0);
    assert_eq!(FRAME[REFUSED_MAPS].load(Relaxed), refused_maps0);
    assert_eq!(REFUSED_TOTAL.load(Relaxed), refused_total0);

    // SAFETY: live maps.
    unsafe {
        free_map(req.as_mut_ptr().cast());
        free_map(p1.as_mut_ptr().cast());
    }
}

#[test]
fn reclaim_is_bounded_and_only_decommits_returned_pages() {
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE};
    let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let _arena = TestArena::open(32, 32 * PAGE as u64);
    let mut pinned = single_virtual_map(PAGE as u64);
    let mut returned = resource_map(20, &[PAGE as u64; 20]);
    assert!(unsafe { alloc_map(pinned.as_mut_ptr()) });
    assert!(unsafe { alloc_map(returned.as_mut_ptr().cast()) });
    unsafe { free_map(returned.as_mut_ptr().cast()) };
    reclaim_kept();
    assert_eq!(state().as_ref().unwrap().warm.bytes, 4 * PAGE as u64);
    reclaim_kept();
    assert_eq!(state().as_ref().unwrap().warm.bytes, 0);
    for i in 0..20 {
        assert_eq!(query_page_state(returned[3 + 3 * i] as usize), MEM_RESERVE);
    }
    assert_eq!(query_page_state(map_dest(&pinned)), MEM_COMMIT);
    unsafe { free_map(pinned.as_mut_ptr()) };
}

#[test]
fn reopening_same_base_waits_for_in_flight_decommit_batch() {
    for fail in [false, true] {
        reopen_during_decommit(fail);
    }
}

fn reopen_during_decommit(fail: bool) {
    use windows_sys::Win32::System::Memory::MEM_COMMIT;
    let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let arena = TestArena::open(1, PAGE as u64);
    let committed0 = COMMITTED.load(Relaxed);
    let base = arena.base;
    let mut first = single_virtual_map(PAGE as u64);
    assert!(unsafe { alloc_map(first.as_mut_ptr()) });
    unsafe { free_map(first.as_mut_ptr()) };
    let batch = {
        let mut g = state();
        let st = g.as_mut().unwrap();
        st.warm.evict_over(0, &mut st.pending_decommits);
        st.take_pending().unwrap()
    };
    assert_eq!(ACTIVE_DECOMMITS.load(Ordering::Acquire), 1);
    let old_gen = batch.arena_gen;
    let worker = std::thread::spawn(move || open(base, PAGE));
    // Wait until the previous state is detached, rather than assuming
    // that the worker has started after a fixed sleep.
    let deadline = std::time::Instant::now() + WAIT_READY_TIMEOUT;
    while state().is_some() {
        assert!(std::time::Instant::now() < deadline);
        std::thread::yield_now();
    }
    assert!(!worker.is_finished());
    assert_eq!(query_page_state(base), MEM_COMMIT);
    FAIL_DECOMMIT.store(fail, Relaxed);
    finish_decommits(Some(batch));
    worker.join().unwrap();
    assert_eq!(ACTIVE_DECOMMITS.load(Ordering::Acquire), 0);
    assert_ne!(state().as_ref().unwrap().arena_gen, old_gen);
    assert!(unsafe { alloc_map(first.as_mut_ptr()) });
    assert_eq!(map_dest(&first), base);
    assert_eq!(query_page_state(base), MEM_COMMIT);
    assert_eq!(COMMITTED.load(Relaxed), committed0 + PAGE as u64);
    unsafe { free_map(first.as_mut_ptr()) };
    drop(arena);
    assert_eq!(COMMITTED.load(Relaxed), committed0);
}

#[test]
fn release_cannot_wrap_the_streaming_budget_counter() {
    with_map_pool(PAGE as u64, 1, |t, _| {
        let before = BREACHES.load(Relaxed);
        t.set_used(1);
        t.release_used(PAGE as u64);
        assert_eq!(t.used(), 0);
        assert_eq!(BREACHES.load(Relaxed), before + 1);
    });
}

#[test]
fn shared_slot_write_survives_last_owner_or_arena_reopen() {
    use windows_sys::Win32::System::Memory::MEM_COMMIT;
    let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    for reopen in [false, true] {
        let committed = COMMITTED.load(Relaxed);
        let arena = TestArena::open(1, PAGE as u64);
        let mut first = single_virtual_map(SLOT as u64);
        let mut neighbor = first;
        let mut whole = single_virtual_map(PAGE as u64);
        // SAFETY: single-chunk maps in a reservation kept alive across open.
        unsafe {
            assert!(alloc_map(first.as_mut_ptr()));
            assert!(alloc_map(neighbor.as_mut_ptr()));
            TEST_WRITING.store(map_dest(&first) + 1, Relaxed);
            free_map(first.as_mut_ptr());
            if reopen {
                // The title starts a new pool with no live allocations.
                TEST_USED.store(0, Relaxed);
                open(arena.base, PAGE);
            } else {
                free_map(neighbor.as_mut_ptr());
            }
            assert_eq!(TEST_USED.load(Relaxed), 0);
            assert!(!alloc_map(whole.as_mut_ptr()));
            // The page no longer holds slots, so a slot's recheck must not look for it.
            assert!(!alloc_map(first.as_mut_ptr()));
            assert_eq!(query_page_state(arena.base), MEM_COMMIT);
            TEST_WRITING.store(0, Relaxed);
            assert!(alloc_map(whole.as_mut_ptr()));
            assert_eq!(map_dest(&whole), arena.base);
            free_map(whole.as_mut_ptr());
        }
        drop(arena);
        assert_eq!(COMMITTED.load(Relaxed), committed);
    }
}

#[test]
fn resting_slots_are_asked_about_only_when_their_class_needs_a_page() {
    let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let _arena = TestArena::open(2, 2 * PAGE as u64);
    let asks = || FRAME[IN_FLIGHT_ASKS].load(Relaxed);
    let mut first = single_virtual_map(SLOT as u64);
    let mut neighbor = first;
    let mut other = first;
    let mut gpu = single_physical_map(15 * SLOT as u64);
    // SAFETY: valid maps in the test arena.
    unsafe {
        assert!(alloc_map(first.as_mut_ptr()));
        assert!(alloc_map(neighbor.as_mut_ptr()));
        TEST_WRITING.store(map_dest(&first), Relaxed);
        free_map(first.as_mut_ptr());
        assert!(alloc_map(gpu.as_mut_ptr()));

        // A page of the class has room: nothing to ask.
        let before = asks();
        assert!(alloc_map(other.as_mut_ptr()));
        assert_eq!(asks(), before);
        // One recheck for the whole map, and none for the slots its
        // refusal gives back.
        let mut refused =
            resource_map(4, &[SLOT as u64, SLOT as u64, SLOT as u64, 15 * SLOT as u64]);
        assert!(!alloc_map(refused.as_mut_ptr().cast()));
        assert_eq!(asks(), before + 1);
        TEST_WRITING.store(0, Relaxed);
        for map in [&mut neighbor, &mut other, &mut gpu] {
            free_map(map.as_mut_ptr());
        }
    }
    assert_eq!(TEST_USED.load(Relaxed), 0);
}

#[test]
fn closing_the_arena_leaves_a_finished_resting_slots_neighbor_committed() {
    use windows_sys::Win32::System::Memory::MEM_COMMIT;
    let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let arena = TestArena::open(1, PAGE as u64);
    let mut first = single_virtual_map(SLOT as u64);
    let mut neighbor = first;
    // SAFETY: single-chunk maps in the test arena.
    unsafe {
        assert!(alloc_map(first.as_mut_ptr()));
        assert!(alloc_map(neighbor.as_mut_ptr()));
        TEST_WRITING.store(map_dest(&first), Relaxed);
        free_map(first.as_mut_ptr());
    }
    TEST_WRITING.store(0, Relaxed);
    clear_arena();
    assert_eq!(query_page_state(map_dest(&neighbor)), MEM_COMMIT);
    assert!(!RETIRED_PAGES.lock().unwrap().contains(&arena.base));
}

/// The placed textures leave at the unmap (vodka v0.9.0 136d72f, dd7dc80):
/// those of the map's GPU blocks and of the slots it gives back, not those of
/// its CPU chunks or of a neighbour's slots.
#[test]
fn unmap_detaches_gpu_blocks_and_only_the_returned_small_slots() {
    use crate::descriptor::stage;
    use crate::resource::placed_unmap_tests::{DESC, present};
    use crate::resource::texture_at;
    const NAME: &str = "pager::tests::warm::unmap_detaches_gpu_blocks_and_only_the_returned_small_slots";
    if crate::pager::alone::run(NAME, &[]) {
        assert!(crate::pager::alone::run(NAME, &[("CMAC_PLACED_UNMAP_EVICT", "0")]));
        return;
    }
    let evict = std::env::var("CMAC_PLACED_UNMAP_EVICT").is_err();
    let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let _arena = TestArena::open(4, 4 * PAGE as u64);
    // One virtual chunk, then a small and a big physical one.
    let mut map = resource_map(1, &[SLOT as u64, SLOT as u64, PAGE as u64]);
    let mut neighbour = single_physical_map(SLOT as u64);
    // SAFETY: both are whole maps.
    unsafe {
        assert!(alloc_map(map.as_mut_ptr().cast()));
        assert!(alloc_map(neighbour.as_mut_ptr()));
    }
    let [cpu, small, block] = [map[3], map[6], map[9]];
    let beside = map_dest(&neighbour) as u64;
    assert_eq!(small / PAGE as u64, beside / PAGE as u64);
    let before = [cpu, small, block, beside].map(|at| texture_at(at, &DESC).unwrap());
    let seq = (stage::seq(), stage::buffer_seq());
    // SAFETY: as above.
    unsafe { free_map(map.as_mut_ptr().cast()) };
    assert_eq!([cpu, small, block, beside].map(present), [true, !evict, !evict, true]);
    let told = stage::changes_in(seq.0, stage::seq()).unwrap();
    assert_eq!(told, if evict { vec![(block, block + 1), (small, small + 1)] } else { Vec::new() });
    assert_eq!(stage::buffer_seq(), seq.1, "no buffer's copy went");
    // The memory handed out again: another texture of the same description,
    // or with the switch off the one before, which is counted.
    let again = texture_at(block, &DESC).unwrap();
    assert_eq!(again == before[2], !evict);
    // (The review's: a view at the address the title unmapped that finds
    // nothing is counted, one elsewhere is not; with the switch off neither.)
    crate::resource::none_at(small);
    crate::resource::none_at(cpu);
    let [placed, held, unmapped, dropped, reused, again, none] = crate::resource::placed_figures();
    assert_eq!((held, unmapped, dropped, reused), if evict { (2, 2, 0, 0) } else { (0, 0, 0, 1) });
    assert_eq!((again, none), if evict { (1, 1) } else { (0, 0) });
    assert_eq!(placed, if evict { 3 } else { 4 });
    let line = minute().unwrap();
    assert!(line.contains("expected 0"));
    assert!(line.contains(if evict { "1 made anew at its address and 1 views there found no texture" } else { "0 made anew" }));
}