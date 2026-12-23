//! The source's tests of its `thread_policy.rs`, line for line: LARP More Better v0.8.1 (commit
//! 82a3657, GPL-3.0-or-later), `apps/larp/src/thread_policy.rs`. Ported 2026-12-22.

use super::*;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::time::Duration;

fn linked_pair(top: i32) -> (sysdep_fake::Pool, sysdep_fake::Pool, sysdep_fake::Worker) {
    let local = sysdep_fake::Pool::new(top);
    let linked = sysdep_fake::Pool::new(top);
    local.link_to(Some(&linked));
    let worker = sysdep_fake::Worker::of(Some(&local));
    (local, linked, worker)
}

#[test]
fn linked_recheck_sees_a_published_linked_job_at_every_priority() {
    for priority in 0..=3usize {
        let (_local, linked, worker) = linked_pair(3);
        assert!(!unsafe { linked_job_waiting(worker.at()) });
        linked.push(priority, 0x1000 + priority as u64);
        assert!(unsafe { linked_job_waiting(worker.at()) }, "priority {priority}");
        assert_eq!(linked.pop(priority), Some(0x1000 + priority as u64));
        assert!(!unsafe { linked_job_waiting(worker.at()) }, "priority {priority} after pop");
    }
}

#[test]
fn linked_recheck_ignores_a_reserved_slot_the_guest_pop_cannot_take_yet() {
    let (_local, linked, worker) = linked_pair(2);
    let pos = linked.reserve(1);
    assert!(!unsafe { linked_job_waiting(worker.at()) });
    assert_eq!(linked.pop(1), None);
    linked.publish(1, pos, 7);
    assert!(unsafe { linked_job_waiting(worker.at()) });
    assert_eq!(linked.pop(1), Some(7));
}

#[test]
fn linked_recheck_looks_only_at_the_linked_pool_while_linked() {
    let (local, linked, worker) = linked_pair(1);
    local.push(0, 1);
    assert!(!unsafe { linked_job_waiting(worker.at()) });
    linked.push(0, 2);
    local.link_to(None);
    assert!(!unsafe { linked_job_waiting(worker.at()) });
    local.link_to(Some(&linked));
    assert!(unsafe { linked_job_waiting(worker.at()) });
    let orphan = sysdep_fake::Worker::of(None);
    assert!(!unsafe { linked_job_waiting(orphan.at()) });
}

#[test]
fn linked_recheck_follows_the_queue_across_its_ring_wrap() {
    let (_local, linked, worker) = linked_pair(0);
    for job in 0..(3 * u64::from(sysdep_fake::QUEUE_SLOTS) + 5) {
        linked.push(0, job);
        assert!(unsafe { linked_job_waiting(worker.at()) }, "job {job}");
        assert_eq!(linked.pop(0), Some(job));
        assert!(!unsafe { linked_job_waiting(worker.at()) }, "job {job} after pop");
    }
}

#[test]
fn linked_recheck_scans_every_queue_up_to_the_pool_top_priority() {
    let (_local, linked, worker) = linked_pair(19);
    linked.push(19, 5);
    assert!(unsafe { linked_job_waiting(worker.at()) });
    assert_eq!(linked.pop(19), Some(5));
    assert!(!unsafe { linked_job_waiting(worker.at()) });
}

#[test]
fn linked_recheck_declines_a_pool_without_queues() {
    let (_local, linked, worker) = linked_pair(1);
    linked.push(1, 9);
    linked.set_top(0);
    assert!(!unsafe { linked_job_waiting(worker.at()) });
    linked.set_top(-1);
    assert!(!unsafe { linked_job_waiting(worker.at()) });
    linked.set_top(1);
    assert!(unsafe { linked_job_waiting(worker.at()) });
    linked.clear_queues();
    assert!(!unsafe { linked_job_waiting(worker.at()) });
    assert!(!unsafe { pool_has_published_job(0) });
}

#[test]
fn render_park_is_opt_in() {
    for value in [None, Some(""), Some("0"), Some("off"), Some("typo")] {
        assert!(!parse_render_park(value), "{value:?}");
    }
    for value in [Some("1"), Some("on"), Some(" ON ")] {
        assert!(parse_render_park(value), "{value:?}");
    }
}

#[test]
fn phase_aware_and_exact_wake_default_on_with_zero_fallback() {
    for value in [None, Some(""), Some("1"), Some("on"), Some("typo")] {
        assert!(parse_default_on(value), "{value:?}");
    }
    for value in [Some("0"), Some(" OFF "), Some("false"), Some("no")] {
        assert!(!parse_default_on(value), "{value:?}");
    }
}

#[test]
fn queue_wake_is_opt_in() {
    for value in [
        None,
        Some(""),
        Some("0"),
        Some("off"),
        Some("no"),
        Some("typo"),
    ] {
        assert_eq!(parse_queue_wake(value), QueueWake::Off, "{value:?}");
    }
    for value in [Some("1"), Some("true"), Some(" ON "), Some("Yes")] {
        assert_eq!(parse_queue_wake(value), QueueWake::One, "{value:?}");
    }
    assert_eq!(parse_queue_wake(Some("cap2")), QueueWake::Cap2);
    assert_eq!(parse_queue_wake(Some("exact")), QueueWake::Exact);
}

#[test]
fn legacy_spin_budget_changes_only_during_render_with_render_park() {
    for active in [false, true, false] {
        assert_eq!(spin_iters(false, false, active), 16);
        assert_eq!(spin_iters(false, true, active), if active { 0 } else { 16 });
    }
}

#[test]
fn phase_aware_spin_is_long_in_update_and_zero_in_render() {
    for render_park in [false, true] {
        assert_eq!(spin_iters(true, render_park, false), UPDATE_SPIN_ITERS);
        assert_eq!(spin_iters(true, render_park, true), 0);
    }
    assert!((64..=128).contains(&UPDATE_SPIN_ITERS));
}

fn slots(awake: &[u32]) -> Vec<AtomicU32> {
    awake.iter().map(|&a| AtomicU32::new(a)).collect()
}

fn woken_by(awake: &[u32], ask: i32) -> (Option<u32>, Vec<usize>, Vec<u32>) {
    let s = slots(awake);
    let mut hit = Vec::new();
    let r = wake_exact(s.len(), ask, |i| &s[i], |i| hit.push(i));
    (r, hit, s.iter().map(|a| a.load(Ordering::SeqCst)).collect())
}

#[test]
fn exact_wake_claims_only_ask_minus_awake_sleepers() {
    assert_eq!(woken_by(&[1, 0, 0, 1, 0], 2), (Some(0), vec![], vec![1, 0, 0, 1, 0]));
    assert_eq!(woken_by(&[1, 0, 0, 1, 0], 4), (Some(2), vec![1, 2], vec![1, 1, 1, 1, 0]));
    assert_eq!(woken_by(&[1, 0, 0, 1, 0], 99), (Some(3), vec![1, 2, 4], vec![1; 5]));
    assert_eq!(woken_by(&[0, 0, 0], 0), (Some(0), vec![], vec![0, 0, 0]));
    assert_eq!(woken_by(&[0, 0, 0], -3), (Some(0), vec![], vec![0, 0, 0]));
    assert_eq!(woken_by(&[], 5), (Some(0), vec![], vec![]));
}

#[test]
fn snapshot_precedes_claim_and_last_job_consumption() {
    let pool = sysdep_fake::Pool::new(0);
    pool.push(0, 123);
    let word = AtomicU32::new(0);
    let sampled = std::cell::Cell::new(false);
    let stats = wake_exact_with_stats(
        1,
        1,
        QueueWake::Off,
        true,
        |_| &word,
        |_| {
            assert!(sampled.get());
            assert_eq!(pool.pop(0), Some(123));
        },
        |limit| {
            assert_eq!(word.load(Ordering::SeqCst), 0);
            assert!(!sampled.replace(true));
            unsafe { published_prefix(pool.at(), limit) }
        },
    )
    .unwrap();
    assert_eq!(stats.published, 1);
    assert_eq!(unsafe { published_prefix(pool.at(), 8) }, 0);
}

#[test]
fn published_prefix_respects_holes_priorities_and_ring_wrap() {
    let pool = sysdep_fake::Pool::new(19);
    for i in 0..2047 {
        pool.push(19, i);
        assert_eq!(pool.pop(19), Some(i));
    }
    pool.push(19, 1);
    pool.push(19, 2);
    let hole = pool.reserve(19);
    pool.push(19, 4);
    pool.push(2, 5);
    assert_eq!(unsafe { published_prefix(pool.at(), 8) }, 3);
    pool.publish(19, hole, 3);
    assert_eq!(unsafe { published_prefix(pool.at(), 4) }, 4);
    assert_eq!(unsafe { published_prefix(pool.at(), 8) }, 5);
    let d = AtomicU32::new(u32::MAX);
    assert_eq!(stable_prefix(&d, 3, |p| p.wrapping_add(1)), 3);
    assert_eq!(
        stable_prefix(&d, 3, |p| {
            d.store(1, Ordering::Release);
            p.wrapping_add(1)
        }),
        0
    );
}

#[test]
fn covered_extras_are_bounded_even_under_contention() {
    for (policy, cap) in [
        (QueueWake::One, 1),
        (QueueWake::Cap2, 2),
        (QueueWake::Exact, 8),
    ] {
        for ready in [0, 1, 5, 49] {
            let s = slots(&[0; 8]);
            let mut hit = vec![];
            let stats = wake_exact_with_stats(
                8,
                i32::MIN,
                policy,
                false,
                |i| &s[i],
                |i| hit.push(i),
                |limit| ready.min(limit),
            )
            .unwrap();
            assert_eq!(hit, (0..ready.min(cap)).collect::<Vec<_>>());
            assert_eq!(stats.extra as usize, hit.len());
        }
        for ask in [0, 1] {
            let s = slots(&[0; 8]);
            let mut hit = vec![];
            let stats = wake_exact_with_stats(
                8,
                ask,
                policy,
                false,
                |i| &s[i],
                |i| hit.push(i),
                |limit| {
                    s[0].store(1, Ordering::SeqCst);
                    limit
                },
            )
            .unwrap();
            let expected = if ask > 0 {
                0
            } else if policy == QueueWake::One {
                1
            } else {
                cap - 1
            };
            assert_eq!(hit, (1..=expected).collect::<Vec<_>>());
            assert_eq!(stats.extra as usize, expected);
            assert!(stats.failed >= 1);
        }
    }
}

fn queue_woken_by(
    awake: &[u32],
    ask: i32,
    queue_wake: bool,
    published: bool,
) -> (WakeStats, Vec<usize>, Vec<u32>, u32) {
    let s = slots(awake);
    let mut hit = Vec::new();
    let asked = std::cell::Cell::new(0);
    let stats = wake_exact_with_stats(
        s.len(),
        ask,
        if queue_wake {
            QueueWake::One
        } else {
            QueueWake::Off
        },
        false,
        |i| &s[i],
        |i| hit.push(i),
        |_| {
            asked.set(asked.get() + 1);
            usize::from(published)
        },
    )
    .unwrap();
    let after = s.iter().map(|a| a.load(Ordering::SeqCst)).collect();
    (stats, hit, after, asked.get())
}

fn stats(woken: u32, awake: usize, sleepers: usize, published: usize, extra: u32) -> WakeStats {
    WakeStats {
        woken,
        awake,
        sleepers,
        published,
        extra,
        failed: 0,
    }
}

#[test]
fn queue_wake_off_never_wakes_when_the_ask_is_covered() {
    for ask in [-1, 0, 1, 2] {
        assert_eq!(
            queue_woken_by(&[1, 0, 0, 1, 0], ask, false, true),
            (stats(0, 2, 3, 0, 0), vec![], vec![1, 0, 0, 1, 0], 0)
        );
    }
}

#[test]
fn queue_wake_wakes_exactly_the_lowest_sleeper_for_a_published_job() {
    for ask in [-1, 0, 1, 2] {
        assert_eq!(
            queue_woken_by(&[1, 0, 0, 1, 0], ask, true, true),
            (stats(1, 2, 3, 1, 1), vec![1], vec![1, 1, 0, 1, 0], 1)
        );
    }
    assert_eq!(
        queue_woken_by(&[0, 0, 1], 1, true, true),
        (stats(1, 1, 2, 1, 1), vec![0], vec![1, 0, 1], 1)
    );
}

#[test]
fn queue_wake_wakes_nothing_without_a_published_job() {
    assert_eq!(
        queue_woken_by(&[1, 0, 0, 1, 0], 2, true, false),
        (stats(0, 2, 3, 0, 0), vec![], vec![1, 0, 0, 1, 0], 1)
    );
}

#[test]
fn queue_wake_adds_nothing_once_the_exact_wake_woke_a_sleeper() {
    assert_eq!(
        queue_woken_by(&[1, 0, 0, 1, 0], 3, true, true),
        (stats(1, 2, 3, 1, 0), vec![1], vec![1, 1, 0, 1, 0], 1)
    );
    assert_eq!(
        queue_woken_by(&[1, 0, 0, 1, 0], 4, true, true),
        (stats(2, 2, 3, 1, 0), vec![1, 2], vec![1, 1, 1, 1, 0], 1)
    );
}

#[test]
fn queue_wake_wakes_nothing_when_every_slot_is_awake() {
    for ask in [0, 1, 3, 9] {
        assert_eq!(
            queue_woken_by(&[1, 1, 1], ask, true, true),
            (stats(0, 3, 0, 0, 0), vec![], vec![1, 1, 1], 0)
        );
    }
    assert_eq!(
        queue_woken_by(&[], 1, true, true),
        (stats(0, 0, 0, 0, 0), vec![], vec![], 0)
    );
}

#[test]
fn queue_wake_skips_a_sleeper_claimed_after_the_scan_and_stops_after_one() {
    let s = slots(&[1, 0, 0, 0]);
    let mut hit = Vec::new();
    let woke = wake_exact_with_stats(
        s.len(),
        1,
        QueueWake::One,
        false,
        |i| &s[i],
        |i| hit.push(i),
        |_| {
            s[1].store(1, Ordering::SeqCst);
            1
        },
    );
    assert_eq!(
        woke,
        Some(WakeStats {
            failed: 1,
            ..stats(1, 1, 3, 1, 1)
        })
    );
    assert_eq!(hit, [2]);
    assert_eq!(
        [1u32, 1, 1, 0],
        [0, 1, 2, 3].map(|i| s[i].load(Ordering::SeqCst))
    );
}

#[test]
fn exact_wake_counts_a_slot_that_woke_after_the_scan_toward_the_ask() {
    let s = slots(&[0, 0, 0]);
    let calls = std::cell::Cell::new(0);
    let mut hit = Vec::new();
    let woken = wake_exact(
        s.len(),
        1,
        |i| {
            if calls.replace(calls.get() + 1) == s.len() {
                s[i].store(1, Ordering::SeqCst);
            }
            &s[i]
        },
        |i| hit.push(i),
    );
    assert_eq!(woken, Some(0));
    assert!(hit.is_empty());
    assert_eq!([1u32, 0, 0], [0, 1, 2].map(|i| s[i].load(Ordering::SeqCst)));
}

#[test]
fn exact_wake_declines_pools_larger_than_its_table() {
    let s = slots(&[0; MAX_EXACT_SLOTS + 1]);
    let mut calls = 0;
    assert_eq!(wake_exact(s.len(), 1, |i| &s[i], |_| calls += 1), None);
    assert_eq!(calls, 0);
    assert!(s.iter().all(|a| a.load(Ordering::SeqCst) == 0));
}

#[test]
fn exact_wake_with_dekker_fence_never_loses_a_wake_under_contention() {
    const WORKERS: usize = 12;
    const BATCHES: usize = 4000;
    let awake = Arc::new((0..WORKERS).map(|_| AtomicU32::new(1)).collect::<Vec<_>>());
    let signaled = Arc::new((0..WORKERS).map(|_| std::sync::atomic::AtomicBool::new(false)).collect::<Vec<_>>());
    let pushed = Arc::new(AtomicUsize::new(0));
    let taken = Arc::new(AtomicUsize::new(0));
    let lost = Arc::new(AtomicUsize::new(0));
    let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let take = |pushed: &AtomicUsize, taken: &AtomicUsize| loop {
        let t = taken.load(Ordering::SeqCst);
        if t >= pushed.load(Ordering::SeqCst) {
            return false;
        }
        if taken.compare_exchange(t, t + 1, Ordering::SeqCst, Ordering::SeqCst).is_ok() {
            return true;
        }
    };
    let signaled_before_done = |flag: &std::sync::atomic::AtomicBool, done: &std::sync::atomic::AtomicBool| {
        while !flag.load(Ordering::SeqCst) && !done.load(Ordering::SeqCst) {
            std::thread::yield_now();
        }
        flag.load(Ordering::SeqCst)
    };
    let handles: Vec<_> = (0..WORKERS)
        .map(|i| {
            let (awake, signaled, pushed, taken, lost, done) = (
                Arc::clone(&awake),
                Arc::clone(&signaled),
                Arc::clone(&pushed),
                Arc::clone(&taken),
                Arc::clone(&lost),
                Arc::clone(&done),
            );
            std::thread::spawn(move || {
                while !done.load(Ordering::SeqCst) {
                    if take(&pushed, &taken) {
                        continue;
                    }
                    signaled[i].store(false, Ordering::SeqCst);
                    awake[i].swap(0, Ordering::SeqCst);
                    if take(&pushed, &taken) {
                        awake[i].store(1, Ordering::SeqCst);
                        continue;
                    }
                    let mut pushed_before = None;
                    let mut gave_up = false;
                    while awake[i].load(Ordering::SeqCst) == 0 && !done.load(Ordering::SeqCst) {
                        std::thread::park_timeout(Duration::from_millis(200));
                        if awake[i].load(Ordering::SeqCst) != 0 {
                            break;
                        }
                        if pushed_before.is_some_and(|p| taken.load(Ordering::SeqCst) < p) {
                            lost.fetch_add(1, Ordering::SeqCst);
                            awake[i].store(1, Ordering::SeqCst);
                            gave_up = true;
                            break;
                        }
                        pushed_before = Some(pushed.load(Ordering::SeqCst));
                    }
                    if !gave_up && awake[i].load(Ordering::SeqCst) != 0 && !signaled_before_done(&signaled[i], &done) {
                        lost.fetch_add(1, Ordering::SeqCst);
                    }
                }
            })
        })
        .collect();
    let threads: Vec<_> = handles.iter().map(|h| h.thread().clone()).collect();
    let mut woken_total = 0u64;
    for batch in 0..BATCHES {
        let k = 1 + batch % 5;
        let p = pushed.load(Ordering::Relaxed);
        pushed.store(p + k, Ordering::Relaxed);
        let woken = wake_exact(WORKERS, k as i32, |i| &awake[i], |i| {
            signaled[i].store(true, Ordering::SeqCst);
            threads[i].unpark();
        })
        .unwrap();
        assert!(woken as usize <= k);
        woken_total += u64::from(woken);
        if batch % 64 == 0 {
            std::thread::yield_now();
        }
    }
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while taken.load(Ordering::SeqCst) < pushed.load(Ordering::SeqCst) && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(1));
    }
    done.store(true, Ordering::SeqCst);
    for t in &threads {
        t.unpark();
    }
    for h in handles {
        h.join().unwrap();
    }
    println!("exact wake stress: pushed={} woken={woken_total} lost={}", pushed.load(Ordering::SeqCst), lost.load(Ordering::SeqCst));
    assert_eq!(taken.load(Ordering::SeqCst), pushed.load(Ordering::SeqCst));
    assert_eq!(lost.load(Ordering::SeqCst), 0, "a sleeping worker missed queued work");
}
