//! Tests of `jobsleep`. The first three are the source's `sysdep_linked_recheck_tests`, which
//! here call `worker_sleep` (the source's `sysdep_worker_wait`) and also say how the sleep ended.
//! The rest are ours: the two places and their bytes, the time limit, our wake on a stand-in
//! pool. 2026-12-22.

use std::cell::UnsafeCell;
use std::sync::atomic::Ordering::{Relaxed, SeqCst};
use std::time::{Duration, Instant};

use super::policy::sysdep_fake::{Pool, Worker};
use super::*;

fn sleeper(linked: &Pool) -> (Pool, Worker) {
    assert!(
        policy::linked_recheck_enabled(),
        "run with CMAC_SYSDEP_LINKED_RECHECK unset or 1"
    );
    let local = Pool::new(1);
    local.link_to(Some(linked));
    let worker = Worker::of(Some(&local));
    worker.set_awake(0);
    (local, worker)
}

#[test]
fn a_worker_about_to_sleep_stays_awake_for_a_published_linked_job() {
    let linked = Pool::new(1);
    let (_local, worker) = sleeper(&linked);
    linked.push(1, 0xABC);
    assert_eq!(unsafe { worker_sleep(worker.at()) }, Park::Linked);
    assert_eq!(worker.awake(), 1);
    assert_eq!(linked.pop(1), Some(0xABC));
}

#[test]
fn a_worker_with_only_an_unpublished_linked_slot_goes_to_sleep() {
    let linked = Pool::new(1);
    let (_local, worker) = sleeper(&linked);
    let _pos = linked.reserve(0);
    assert_eq!(unsafe { worker_sleep(worker.at()) }, Park::TimeLimit);
    assert_eq!(worker.awake(), 0);
}

#[test]
fn a_worker_whose_pool_is_unlinked_goes_to_sleep() {
    let linked = Pool::new(1);
    let (local, worker) = sleeper(&linked);
    linked.push(0, 1);
    local.link_to(None);
    assert_eq!(unsafe { worker_sleep(worker.at()) }, Park::TimeLimit);
    assert_eq!(worker.awake(), 0);
}

// Ours from here.

/// A stand-in pool with `n` worker slots laid out as the title's: the pool's `+0x00` its slots,
/// `+0x14` how many; a slot 0x40 bytes, `+0x08` its pool, `+0x10` its awake word.
struct Slots {
    pool: Pool,
    slots: Box<[UnsafeCell<[u64; 8]>]>,
}

impl Slots {
    fn new(n: usize) -> Self {
        let pool = Pool::new(1);
        let slots: Box<[UnsafeCell<[u64; 8]>]> = (0..n).map(|_| UnsafeCell::new([0; 8])).collect();
        let made = Self { pool, slots };
        // SAFETY: memory of ours, of the sizes written.
        unsafe {
            (made.pool.at() as *mut usize).write_volatile(made.slot(0));
            ((made.pool.at() + 0x14) as *mut u32).write_volatile(n as u32);
            for i in 0..n {
                ((made.slot(i) + 0x08) as *mut usize).write_volatile(made.pool.at());
            }
        }
        made
    }

    fn slot(&self, i: usize) -> usize {
        UnsafeCell::raw_get(self.slots.as_ptr()) as usize + i * 0x40
    }

    fn awake(&self, i: usize) -> u32 {
        // SAFETY: a slot of ours.
        unsafe { ((self.slot(i) + 0x10) as *const u32).read_volatile() }
    }

    fn set_awake(&self, i: usize, value: u32) {
        // SAFETY: a slot of ours.
        unsafe { ((self.slot(i) + 0x10) as *mut u32).write_volatile(value) }
    }

    fn all(&self) -> Vec<u32> {
        (0..self.slots.len()).map(|i| self.awake(i)).collect()
    }
}

#[test]
fn the_switch_is_on_unless_a_word_for_off() {
    for value in [None, Some(""), Some("typo")] {
        assert_eq!(parse_job_futex(value), JOB_FUTEX_DEFAULT, "{value:?}");
    }
    for value in [Some("1"), Some("on"), Some(" TRUE "), Some("yes")] {
        assert!(parse_job_futex(value), "{value:?}");
    }
    for value in [Some("0"), Some("off"), Some(" OFF "), Some("false"), Some("no")] {
        assert!(!parse_job_futex(value), "{value:?}");
    }
    // As the source ships it.
    const { assert!(JOB_FUTEX_DEFAULT) };
}

/// The places within one page of ours.
fn page_sites() -> Sites {
    Sites { wake: 0x100, signal: 0x40, sleep_path: 0x200, ..SITES }
}

/// A page of ours with the build's bytes at the places of `sites`; never run.
unsafe fn page_with(sites: &Sites) -> *mut u8 {
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc};
    // SAFETY: a fresh page; every place of `sites` lies inside it.
    unsafe {
        let page = VirtualAlloc(std::ptr::null(), 4096, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE).cast::<u8>();
        assert!(!page.is_null());
        for (_, rva, bytes) in sites.compared() {
            assert!(rva + bytes.len() <= 4096);
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), page.add(rva), bytes.len());
        }
        page
    }
}

unsafe fn page_bytes(page: *const u8) -> Vec<u8> {
    // SAFETY: the page of `page_with`.
    unsafe { std::slice::from_raw_parts(page, 4096) }.to_vec()
}

unsafe fn free_page(page: *mut u8) {
    use windows_sys::Win32::System::Memory::{MEM_RELEASE, VirtualFree};
    // SAFETY: the page of `page_with`.
    unsafe { VirtualFree(page.cast(), 0, MEM_RELEASE) };
}

#[test]
fn the_places_are_the_ones_read_in_the_build() {
    assert_eq!((SITES.wake, SITES.wake_bytes.len()), (0x4DA_4240, 150));
    assert_eq!((SITES.signal, SITES.signal_bytes.len()), (0x4DA_4200, 60));
    assert_eq!((SITES.sleep_path, SITES.sleep_bytes.len()), (0x221_C381, 105));
    // The sleep: mov rcx, [rsi+18h]; call rel32, at +0x221c3b9.
    assert_eq!(SITES.sleep_path + WAIT_AT, 0x221_C3B9);
    assert_eq!(SITES.sleep_bytes[WAIT_AT..WAIT_AT + WAIT_LEN], [0x48, 0x8B, 0x4E, 0x18, 0xE8, 0x0E, 0xC1, 0xF5, 0xFD]);
    // The call goes to the wait's thunk at +0x1784d0 (mov edx, -1; jmp [WaitForSingleObject]).
    let rel = i32::from_le_bytes(SITES.sleep_bytes[WAIT_AT + 5..WAIT_AT + 9].try_into().unwrap());
    assert_eq!((SITES.sleep_path + WAIT_AT + 9).wrapping_add_signed(rel as isize), 0x17_84D0);
    // After it the loop reads the pool's running word and goes round: mov eax, [rdi+20h].
    assert_eq!(SITES.sleep_bytes[WAIT_AT + WAIT_LEN..WAIT_AT + WAIT_LEN + 3], [0x8B, 0x47, 0x20]);
    // Before it the worker clears its awake word with a full barrier: xor eax, eax; xchg [rsi+10h], eax.
    assert_eq!(SITES.sleep_bytes[0x17..0x1C], [0x31, 0xC0, 0x87, 0x46, 0x10]);
    // The wake's entry, as the source names it.
    assert_eq!(
        SITES.wake_bytes[..WAKE_ENTRY],
        [0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x20, 0x8B, 0x71, 0x14, 0x48, 0x85, 0xF6]
    );
    // The wake's caller calls it and jumps to it, and nothing else of the two is a call.
    let call = i32::from_le_bytes(SITES.signal_bytes[0x14..0x18].try_into().unwrap());
    assert_eq!((SITES.signal + 0x18).wrapping_add_signed(call as isize), SITES.wake);
    let jump = i32::from_le_bytes(SITES.signal_bytes[0x38..0x3C].try_into().unwrap());
    assert_eq!((SITES.signal + 0x3C).wrapping_add_signed(jump as isize), SITES.wake);
    // What is written lies inside what is compared.
    let compared = SITES.compared();
    for (at, len) in SITES.written() {
        assert!(compared.iter().any(|&(_, rva, bytes)| rva <= at && at + len <= rva + bytes.len()), "{at:#x}");
    }
}

/// One byte that is not the build's, at either place or in what stands around it: nothing is
/// written anywhere, and the answer names the place.
#[test]
fn a_byte_that_is_not_the_builds_leaves_both_places_untouched() {
    let sites = page_sites();
    let cases: [(&str, usize, usize); 9] = [
        ("the wake", sites.wake, 0),
        ("the wake", sites.wake, WAKE_ENTRY - 1),
        ("the wake", sites.wake, sites.wake_bytes.len() - 1),
        ("the wake's caller", sites.signal, 0),
        ("the wake's caller", sites.signal, sites.signal_bytes.len() - 1),
        ("the worker's sleep", sites.sleep_path, 0),
        ("the worker's sleep", sites.sleep_path, WAIT_AT),
        ("the worker's sleep", sites.sleep_path, WAIT_AT + WAIT_LEN - 1),
        ("the worker's sleep", sites.sleep_path, sites.sleep_bytes.len() - 1),
    ];
    for (what, rva, at) in cases {
        // SAFETY: a page of ours with every place inside; nothing in it is run.
        unsafe {
            let page = page_with(&sites);
            *page.add(rva + at) ^= 1;
            let before = page_bytes(page);
            let original = AtomicUsize::new(0);
            let answer = install_sites(page as usize, &sites, 0x1111, 0x2222, &original);
            assert_eq!(answer, Err(Outcome::OtherCode(what, rva)), "{what} +{at:#x}");
            assert_eq!(page_bytes(page), before, "{what} +{at:#x}: a byte was written");
            assert_eq!(original.load(SeqCst), 0);
            // The whole, with the switch on and the build known: the same answer, and still nothing.
            assert_eq!(install_with(true, true, page as usize, &sites), Outcome::OtherCode(what, rva));
            assert_eq!(page_bytes(page), before);
            free_page(page);
        }
    }
    assert!(!CLAIMED.load(SeqCst), "a refused install must not count as the one install");
}

#[test]
fn off_and_another_build_read_and_write_nothing() {
    let sites = page_sites();
    // SAFETY: as above. With the switch off or another build not even the page is read: null will do.
    unsafe {
        let page = page_with(&sites);
        let before = page_bytes(page);
        assert_eq!(install_with(false, true, page as usize, &sites), Outcome::Off);
        assert_eq!(install_with(true, false, page as usize, &sites), Outcome::OtherBuild);
        assert_eq!(page_bytes(page), before);
        free_page(page);
        assert_eq!(install_with(false, true, 0, &sites), Outcome::Off);
        assert_eq!(install_with(true, false, 0, &sites), Outcome::OtherBuild);
    }
    assert!(!CLAIMED.load(SeqCst));
}

/// The address a five-byte `E8`/`E9` at `at` goes to.
unsafe fn branch_target(at: *const u8) -> usize {
    // SAFETY: five readable bytes, by the caller.
    let rel = i32::from_le_bytes(unsafe { [*at.add(1), *at.add(2), *at.add(3), *at.add(4)] });
    (at as usize + 5).wrapping_add_signed(rel as isize)
}

#[test]
fn both_places_go_in_when_every_byte_is_the_builds() {
    let sites = page_sites();
    let (wake, wait) = (0x1111_2222_3333_4444usize, 0x5555_6666_7777_8888usize);
    // SAFETY: a page of ours; the code written into it and beside it is read, never run.
    unsafe {
        let page = page_with(&sites);
        let before = page_bytes(page);
        let original = AtomicUsize::new(0);
        assert_eq!(install_sites(page as usize, &sites, wake, wait, &original), Ok(()));
        let after = page_bytes(page);
        // The wake's entry: a jump to a relay that jumps to our wake; traps over the rest.
        let entry = &after[sites.wake..sites.wake + WAKE_ENTRY];
        assert_eq!(entry[0], 0xE9);
        assert!(entry[5..].iter().all(|&b| b == 0xCC));
        let relay = branch_target(page.add(sites.wake)) as *const u8;
        assert_eq!(std::slice::from_raw_parts(relay, 6), [0xFF, 0x25, 0, 0, 0, 0]);
        assert_eq!(relay.add(6).cast::<usize>().read_unaligned(), wake);
        // The title's wake stays callable: the displaced entry, then a jump back behind it.
        let copy = original.load(SeqCst) as *const u8;
        assert!(!copy.is_null());
        assert_eq!(std::slice::from_raw_parts(copy, WAKE_ENTRY), &sites.wake_bytes[..WAKE_ENTRY]);
        assert_eq!(std::slice::from_raw_parts(copy.add(WAKE_ENTRY), 6), [0xFF, 0x25, 0, 0, 0, 0]);
        assert_eq!(copy.add(WAKE_ENTRY + 6).cast::<usize>().read_unaligned(), page as usize + sites.wake + WAKE_ENTRY);
        // The sleep: a call to a stub (mov rcx, rsi; jmp [rip+0]; our wait), then four no-ops.
        let at = sites.sleep_path + WAIT_AT;
        assert_eq!(after[at], 0xE8);
        assert_eq!(after[at + 5..at + WAIT_LEN], [0x90; 4]);
        let stub = branch_target(page.add(at)) as *const u8;
        assert_eq!(std::slice::from_raw_parts(stub, 9), [0x48, 0x89, 0xF1, 0xFF, 0x25, 0, 0, 0, 0]);
        assert_eq!(stub.add(9).cast::<usize>().read_unaligned(), wait);
        // Nothing else in the page changed.
        let written = sites.written();
        for (i, (&now, &was)) in after.iter().zip(&before).enumerate() {
            if !written.iter().any(|&(at, len)| (at..at + len).contains(&i)) {
                assert_eq!(now, was, "+{i:#x}");
            }
        }
        free_page(page);
    }
}

/// The sleep cannot be written (here: its bytes differ and the comparison is left out): the
/// wake's entry is as the title has it again, so no wake of ours runs without our sleep.
#[test]
fn a_sleep_that_cannot_be_written_takes_the_wake_out_again() {
    let sites = page_sites();
    // SAFETY: as above.
    unsafe {
        let page = page_with(&sites);
        *page.add(sites.sleep_path + WAIT_AT + 1) ^= 1;
        let before = page_bytes(page);
        let original = AtomicUsize::new(0);
        let answer = place(page as usize, &sites, 0x1111, 0x2222, &original);
        let (what, why) = answer.expect_err("the sleep's bytes differ");
        assert_eq!(what, "the worker's sleep");
        assert!(why.contains("put back"), "{why}");
        assert_eq!(page_bytes(page), before);
        free_page(page);
    }
}

/// No hook of the table for this build names bytes inside what is compared here (it would make
/// the comparison fail in the game and turn this off), and the nearest places of other parts lie
/// apart from the two places written.
#[test]
fn the_places_and_the_other_hooks_lie_apart() {
    let table = cmac_game::hooks::hooks(crate::title_opt::TITLE_IMAGE_BLAKE3).unwrap();
    let text = format!("{table:?}");
    let spans: Vec<(usize, usize)> = text
        .split("rva: ")
        .skip(1)
        .filter_map(|rest| {
            let (at, rest) = rest.split_once(", ")?;
            let (_, bytes) = rest.split_once(": [")?;
            let (bytes, _) = bytes.split_once(']')?;
            Some((at.parse().ok()?, bytes.split(", ").count()))
        })
        .collect();
    assert!(spans.len() > 100, "{}", spans.len());
    // Other parts' places that stand nearest (from their sources): the queue's pop that `spinfix`
    // replaces, the call `cmac_hle::joinwake` retargets, the unlock other hooks jump to, a pool's
    // release in `cmac-game` `mips.rs`, the thread start `placement::roles` compares.
    let near: [(usize, usize); 5] = [(0x4D9_DA60, 8), (0x5D_F640, 5), (0x4D9_DAB0, 8), (0x221_C130, 16), (0x221_C1F0, 16)];
    for (_, rva, bytes) in SITES.compared() {
        for &(at, len) in spans.iter().chain(&near) {
            assert!(at + len <= rva || rva + bytes.len() <= at, "a hook at {at:#x} lies in what is compared at {rva:#x}");
        }
    }
}

/// `cmac_hle::joinwake` compares the wake's bytes as the title has them: ours goes in after it.
#[test]
fn the_install_comes_after_join_wakes() {
    let run = include_str!("../run.rs");
    let join = run.find("cmac_hle::joinwake::install(").expect("run.rs installs the join wake");
    let ours = run.find("crate::jobsleep::install(").expect("run.rs installs the job sleep");
    assert!(join < ours, "jobsleep::install must come after joinwake::install");
    assert_eq!(run.matches("crate::jobsleep::install(").count(), 1);
}

/// The title's rule (+0x4da4240): ask = min(ask, workers) - the awake ones; that many sleepers,
/// from the first slot on.
#[test]
fn our_wake_claims_the_sleepers_the_titles_would() {
    let s = Slots::new(4);
    let cases: [([u32; 4], i32, [u32; 4]); 8] = [
        ([1, 0, 0, 0], 3, [1, 1, 1, 0]),
        ([0, 0, 0, 0], 1, [1, 0, 0, 0]),
        ([0, 1, 0, 1], 2, [0, 1, 0, 1]),
        ([0, 1, 0, 1], 3, [1, 1, 0, 1]),
        ([0, 0, 0, 0], 9, [1, 1, 1, 1]),
        ([0, 0, 0, 0], 0, [0, 0, 0, 0]),
        ([0, 0, 0, 0], -5, [0, 0, 0, 0]),
        ([1, 1, 1, 1], 4, [1, 1, 1, 1]),
    ];
    for (awake, ask, expect) in cases {
        for (i, &value) in awake.iter().enumerate() {
            s.set_awake(i, value);
        }
        // SAFETY: a stand-in with the title's layout.
        unsafe { wake_workers(s.pool.at(), ask) };
        assert_eq!(s.all(), expect, "{awake:?} asked {ask}");
    }
    // A pool without workers, and one whose slots are not there: nothing, as the title's.
    let empty = Pool::new(1);
    // SAFETY: as above.
    unsafe { wake_workers(empty.at(), 4) };
}

/// A sleep through our sleep, ended by our wake: the sleeper comes back claimed, in whichever way
/// this process waits (event or address). It sleeps again after a time limit, as in the title's loop.
#[test]
fn our_wake_ends_our_sleep() {
    let s = Slots::new(1);
    let (pool, slot) = (s.pool.at(), s.slot(0));
    for _ in 0..40 {
        s.set_awake(0, 0);
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::scope(|scope| {
            scope.spawn(move || {
                tx.send(()).unwrap();
                // SAFETY: a stand-in slot.
                while unsafe { worker_sleep(slot) } != Park::Claimed {}
            });
            rx.recv_timeout(Duration::from_secs(10)).unwrap();
            std::thread::sleep(Duration::from_millis(1));
            // SAFETY: a stand-in pool.
            unsafe { wake_workers(pool, 1) };
        });
        assert_eq!(s.awake(0), 1);
    }
}
/// While anyone of a pool sleeps, the sleeper that a wake claims last looks again after a
/// millisecond; the others have the longer limit.
#[test]
fn the_highest_sleeper_of_a_pool_keeps_the_watch() {
    let s = Slots::new(4);
    // SAFETY: a stand-in with the title's layout.
    let limits = || -> Vec<u32> { (0..4).map(|i| unsafe { sleep_limit_ms(s.slot(i)) }).collect() };
    let (watch, rest) = (WATCH_MS, SYSDEP_WAIT_TIMEOUT_MS);
    assert_eq!(limits(), [rest, rest, rest, watch]);
    s.set_awake(3, 1);
    assert_eq!(limits()[..3], [rest, rest, watch]);
    s.set_awake(2, 1);
    s.set_awake(1, 1);
    assert_eq!(limits()[0], watch);
    // One wake after another: the watcher is the last to go.
    for i in 0..4 {
        s.set_awake(i, 0);
    }
    for asked in 1..4 {
        // SAFETY: as above.
        unsafe { wake_workers(s.pool.at(), asked) };
        assert_eq!(s.awake(3), 0, "asked {asked}");
        assert_eq!(limits()[3], watch);
    }
}

/// A job is queued just before the worker sleeps and its wake never comes: the worker finds it
/// after its short sleep.
#[test]
fn a_wake_that_never_comes_costs_the_watch_and_no_hang() {
    let s = Slots::new(1);
    s.pool.push(0, 9);
    let start = Instant::now();
    sysdep_worker_wait(s.slot(0));
    assert!(start.elapsed() < Duration::from_secs(5));
    assert_eq!(s.awake(0), 1);
    assert_eq!(s.pool.pop(0), Some(9));
}

/// A wake that comes just before the sleep: the worker finds itself claimed and does not wait.
#[test]
fn a_wake_just_before_the_sleep_is_not_lost() {
    let s = Slots::new(1);
    for _ in 0..1000 {
        s.set_awake(0, 0);
        // SAFETY: a stand-in with the title's layout.
        unsafe {
            wake_workers(s.pool.at(), 1);
            assert_eq!(worker_sleep(s.slot(0)), Park::Claimed);
        }
    }
}

/// Nobody wakes the worker: the sleep ends by its time limit, not later, and the worker goes on
/// awake, as the title's loop expects a worker back from its sleep, and is counted.
#[test]
fn a_sleep_nobody_ends_stops_at_the_time_limit_and_goes_on_awake() {
    let pool = Pool::new(1);
    let worker = Worker::of(Some(&pool));
    worker.set_awake(0);
    let before = TIME_LIMITS.load(Relaxed);
    let start = Instant::now();
    sysdep_worker_wait(worker.at());
    let took = start.elapsed();
    assert!(took < Duration::from_secs(5), "{took:?}");
    assert_eq!(worker.awake(), 1);
    assert!(TIME_LIMITS.load(Relaxed) > before);
    // A worker that is claimed already does not wait at all and is no time limit.
    assert_eq!(unsafe { worker_sleep(worker.at()) }, Park::Claimed);
}

#[test]
fn a_job_is_stranded_only_when_no_worker_that_takes_it_is_awake() {
    // The asking worker is slot 0 of `own`; `own` takes from `linked` too, and `linked`'s wakes go on to `own`.
    let own = Slots::new(2);
    let linked = Slots::new(1);
    own.pool.link_to(Some(&linked.pool));
    // SAFETY: stand-ins of ours.
    unsafe { ((linked.pool.at() + 0x28) as *mut usize).write_volatile(own.pool.at()) };
    let stranded = || unsafe { policy::stranded_job(own.slot(0)) };
    assert!(!stranded(), "nothing is queued");

    own.pool.push(0, 1);
    own.set_awake(1, 1);
    assert!(!stranded(), "the other worker of the pool is awake");
    own.set_awake(1, 0);
    assert!(stranded(), "a job in the own pool and every worker of it asleep");
    assert_eq!(own.pool.pop(0), Some(1));
    assert!(!stranded());

    let reserved = linked.pool.reserve(1);
    assert!(!stranded(), "a place reserved is no job yet");
    linked.pool.publish(1, reserved, 2);
    linked.set_awake(0, 1);
    assert!(!stranded(), "the linked pool's own worker is awake");
    linked.set_awake(0, 0);
    assert!(stranded(), "a job in the linked pool, its worker and ours asleep");
    own.set_awake(1, 1);
    assert!(!stranded(), "a worker of the own pool is awake and takes from the linked pool");
    own.set_awake(1, 0);
    assert_eq!(linked.pool.pop(1), Some(2));

    // A job in the own pool, whose wakes go on to another pool with a worker awake.
    let spill = Slots::new(1);
    // SAFETY: stand-ins of ours.
    unsafe { ((own.pool.at() + 0x28) as *mut usize).write_volatile(spill.pool.at()) };
    own.pool.push(1, 3);
    assert!(stranded());
    spill.set_awake(0, 1);
    assert!(!stranded(), "a worker of the pool the wakes go on to is awake");
}

/// The count that is warned of: a time limit that finds a job nobody is awake for.
#[test]
fn a_time_limit_that_finds_a_stranded_job_is_counted() {
    let own = Slots::new(2);
    own.pool.push(0, 7);
    let before = (TIME_LIMITS.load(Relaxed), STRANDED.load(Relaxed));
    sysdep_worker_wait(own.slot(0));
    assert_eq!(own.awake(0), 1, "the worker goes on awake and will take the job");
    assert!(TIME_LIMITS.load(Relaxed) > before.0);
    assert!(STRANDED.load(Relaxed) > before.1);
    assert_eq!(own.pool.pop(0), Some(7));
}

/// `CMAC_JOB_STANDBY`: as many seats as asked for, only for workers of the first pool, each given
/// back; and a wake takes the worker that has one, wherever its slot is.
#[test]
fn a_wake_takes_the_worker_on_standby_first() {
    let (s, seats) = (Slots::new(4), standby::Seats::new());
    let (pool, slot) = (s.pool.at(), s.slot(2));
    // SAFETY: stand-ins with the title's layout, here and below.
    let take = |i: usize, most| unsafe { seats.take(s.slot(i), most) };
    assert!(take(0, 0).is_none());
    let (one, two) = (take(1, 2).unwrap(), take(3, 2).unwrap());
    assert!(take(0, 2).is_none(), "both seats are taken");
    assert_eq!(seats.ready(), 0b1010);
    drop((one, two));
    assert_eq!(seats.ready(), 0);

    // SAFETY: the word of a stand-in slot, which outlives the threads.
    let word = |slot: usize| unsafe { &*((slot + 0x10) as *const AtomicU32) };
    std::thread::scope(|scope| {
        let worker = scope.spawn(|| unsafe { seats.take(slot, 1) }.unwrap().look(word(slot), Duration::from_secs(20), || true));
        let end = Instant::now() + Duration::from_secs(10);
        while seats.ready() == 0 && Instant::now() < end {
            std::thread::yield_now();
        }
        unsafe { wake_workers_first(pool, 1, seats.ready()) };
        assert!(worker.join().unwrap(), "claimed while it looked");
    });
    assert_eq!((s.all(), seats.ready()), (vec![0, 0, 1, 0], 0));
    // The next wake finds nobody on standby: from the first slot on, as ever.
    unsafe { wake_workers_first(pool, 2, seats.ready()) };
    assert_eq!(s.all(), [1, 0, 1, 0]);

    // Nobody comes, or the tick is over: it goes on to its sleep with the word untouched.
    assert!(!take(3, 1).unwrap().look(word(s.slot(3)), Duration::from_micros(200), || true));
    assert!(!take(3, 1).unwrap().look(word(s.slot(3)), Duration::from_secs(20), || false));
    assert_eq!((s.awake(3), seats.ready()), (0, 0));

    // Another pool's worker gets no seat, and its pool's wakes keep their order.
    unsafe { ((pool + 0x10) as *mut u32).write_volatile(1) };
    assert!(take(3, 4).is_none());
    unsafe { wake_workers_first(pool, 3, 0b1000) };
    assert_eq!(s.all(), [1, 1, 1, 0]);
}

/// A worker on standby is called first, so the highest of the others keeps the watch.
#[test]
fn a_worker_on_standby_keeps_no_watch() {
    let s = Slots::new(3);
    // SAFETY: a stand-in with the title's layout.
    let watch = |ready| -> Vec<bool> { (0..3).map(|i| unsafe { policy::keeps_watch_beside(s.slot(i), ready) }).collect() };
    assert_eq!(watch(0), [false, false, true]);
    assert_eq!(watch(0b100)[..2], [false, true]);
    assert_eq!(watch(0b110)[..1], [true]);
}

/// Unset, there is no standby: no seat, and the wakes go as before.
#[test]
fn without_the_switch_nobody_stands_ready() {
    assert!(std::env::var_os("CMAC_JOB_STANDBY").is_none(), "run with CMAC_JOB_STANDBY unset");
    standby::ticking(true);
    assert!(!standby::wanted());
    assert_eq!(standby::ready(), 0);
    standby::ticking(false);
}

/// `CMAC_JOB_RAISE`: a worker says which slot of the first pool is its own; one of another pool that it
/// is none, and one without a pool yet nothing, so that it is asked again. Unset, none is told of.
#[test]
fn a_worker_knows_its_place_in_the_first_pool() {
    let s = Slots::new(3);
    // SAFETY: stand-ins with the title's layout, here and below.
    let place = |i: usize| unsafe { standby::place(s.slot(i)) };
    assert_eq!((place(0), place(2)), (Some((true, 0)), Some((true, 2))));
    unsafe { ((s.pool.at() + 0x10) as *mut u32).write_volatile(1) };
    assert_eq!(place(2), Some((false, 2)));
    unsafe { ((s.slot(2) + 0x08) as *mut usize).write_volatile(0) };
    assert_eq!(place(2), None);
    assert!(std::env::var_os("CMAC_JOB_RAISE").is_none(), "run with CMAC_JOB_RAISE unset");
    assert!(!raise::on());
}

/// The way from the title's wait to a raised thread, `CMAC_JOB_RAISE=2` set, in a process of its own: of
/// threads that wait as the title's do, the first pool's first two go up and back, its third and one of
/// another pool stay as they are.
#[test]
fn a_worker_that_waits_makes_itself_known_and_is_raised() {
    use std::os::windows::io::AsRawHandle;

    const CHILD: &str = "CMAC_TEST_JOB_RAISE_WAIT";
    if std::env::var_os(CHILD).is_none() {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child
            .args(["--exact", std::thread::current().name().unwrap()])
            .env(CHILD, "1")
            .env("CMAC_JOB_RAISE", "2")
            .env("CMAC_CORES", "free")
            .env("CMAC_TITLE_PRIORITY_MAX", "off");
        for unset in ["CMAC_JOB_RAISE_LEVEL", "CMAC_THREAD_ROLES", "CMAC_JOB_PRIO"] {
            child.env_remove(unset);
        }
        let output = child.output().unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed;"),
            "{stdout}{}",
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    if std::thread::available_parallelism().map_or(0, |n| n.get()) <= 8 {
        return; // (No raise on such a PC.)
    }
    raise::start(true);
    assert!(raise::on());
    // Never freed: the threads look at them until this process ends.
    let (first, other): (&Slots, &Slots) = (Box::leak(Box::new(Slots::new(3))), Box::leak(Box::new(Slots::new(1))));
    // SAFETY: a stand-in with the title's layout, here and below.
    unsafe { ((other.pool.at() + 0x10) as *mut u32).write_volatile(1) };
    let threads = [first.slot(0), first.slot(1), first.slot(2), other.slot(0)].map(|slot| {
        // As the title's loop: its awake word cleared, then the wait.
        std::thread::spawn(move || {
            loop {
                unsafe { &*((slot + 0x10) as *const AtomicU32) }.store(0, SeqCst);
                sysdep_worker_wait(slot);
            }
        })
    });
    let levels = || {
        threads.each_ref().map(|thread: &std::thread::JoinHandle<()>| {
            // SAFETY: a live thread's handle.
            unsafe { windows_sys::Win32::System::Threading::GetThreadPriority(thread.as_raw_handle()) }
        })
    };
    // Frames of 2.5 ms, for all of which the render thread stands.
    let frame = || {
        raise::tick_asked();
        raise::tick_began();
        raise::recording(true);
        raise::recording(false);
        let began = Instant::now();
        while began.elapsed() < Duration::from_micros(2_500) {
            std::hint::spin_loop();
        }
        raise::flipped();
    };
    let frames = (0..1_000).take_while(|_| levels()[1] == 0).inspect(|_| frame()).count();
    assert_eq!(levels(), [1, 1, 0, 0], "after {frames} frames");
    std::thread::sleep(Duration::from_nanos(cmac_gpu::stagetimes::APART + 20_000_000));
    raise::flipped();
    assert_eq!(levels(), [0; 4]);
}

/// sc-everything-04: with `CMAC_AMD_JOB_WATCH_MS` unset (and on every card but AMD's) the watch is
/// today's 1 ms, so the off path sleeps as before.
#[test]
fn the_watch_stays_one_millisecond_unless_asked_on_an_amd_card() {
    use cmac_gpu::amd_speed::registry::{JOB_WATCH_MAX_MS, JOB_WATCH_MS, job_watch_ms, job_watch_plan};
    assert!(std::env::var_os(JOB_WATCH_MS).is_none(), "run with {JOB_WATCH_MS} unset");
    assert_eq!(WATCH_MS, 1);
    assert_eq!(WATCH.load(Relaxed), WATCH_MS);
    assert_eq!(job_watch_ms(WATCH_MS), WATCH_MS);
    assert_eq!(job_watch_plan(Some("4"), false, WATCH_MS), Some((WATCH_MS, 0, 4)));
    assert_eq!(job_watch_plan(Some("4"), true, WATCH_MS), Some((4, 1, 4)));
    assert_eq!(JOB_WATCH_MAX_MS, SYSDEP_WAIT_TIMEOUT_MS, "the watch never outlasts the rest limit");
}
