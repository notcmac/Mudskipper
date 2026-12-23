//! A large write into the fed heap's upload memory shared with helper threads.
//!
//! Ported 2026-12-22 from LARP More Better v0.8.1 (larp-more-better/larp-more-better, commit
//! 82a3657, GPL-3.0-or-later), `crates/larp-gpu/src/heapfeed/fastcopy.rs`: the pool, its rules
//! and its tests (`LARP_HEAPFEED_FAST_COPY`, `_MIN`, `_THREADS`, `_SPIN_US`; off there).
//! `CMAC_HEAPFEED_FAST_COPY` here, on unless `0`, with `CMAC_HEAPFEED_FAST_COPY_MIN`
//! (bytes from which a write is shared, 256 KiB), `CMAC_HEAPFEED_FAST_COPY_THREADS` (helpers, 2)
//! and `CMAC_HEAPFEED_FAST_COPY_SPIN_US` (how long a helper spins for the next one, 20).
//!
//! **Different from More Better**, whose helpers copy a batch of announcements into the heap in
//! the card's memory. This feed writes upload memory, joins the small announcements itself, and
//! has one large one a frame (the frame heap's flip, about 12 MiB, copied by one title thread):
//! that one is cut into pieces ([`cut`]) and shared ([`share`]).
//!
//! Nothing is remembered between two writes. What has to hold for each: the submission that
//! takes the copy waits until the announcing thread lets its writer count go
//! (`super::Pending::take`), and that happens only after [`Pool::run`] returned, which is after
//! every helper's piece has landed and its stores are fenced ([`Job::work`]). A piece whose
//! read faulted is read again by the announcing thread with the kernel's help, as a whole write
//! is. Two pieces never read one page of title memory nor write one byte.
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread::Thread;
use std::time::{Duration, Instant};

const DEFAULT_HELPERS: usize = 2;
const MOST_HELPERS: usize = 8;
const DEFAULT_MIN_BYTES: usize = 256 << 10;
const DEFAULT_SPIN_US: usize = 20;
const MOST_SPIN_US: usize = 1000;
const PAGE: usize = 4096;

type Copier = fn(usize, *mut u8, usize) -> bool;

/// `CMAC_HEAPFEED_FAST_COPY`: read once, said once.
fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::lmbsmall::on(&ON, "CMAC_HEAPFEED_FAST_COPY", "large writes of the fed heap are shared with helper threads")
}

/// The fewest bytes a write is ever shared from, whatever the switch says.
const LEAST: usize = 64 << 10;

fn min_bytes() -> usize {
    static MIN: OnceLock<usize> = OnceLock::new();
    *MIN.get_or_init(|| crate::lmbsmall::number("CMAC_HEAPFEED_FAST_COPY_MIN", DEFAULT_MIN_BYTES, LEAST, usize::MAX))
}

/// `len` bytes from `src` to `dst` in pieces of about `piece` bytes, cut at the title's pages:
/// no two pieces read one page.
fn cut(src: usize, dst: usize, len: usize, piece: usize) -> Vec<Piece> {
    let piece = piece.next_multiple_of(PAGE).max(PAGE);
    let mut pieces = Vec::with_capacity(len / piece + 2);
    let mut at = 0;
    while at < len {
        // (The first piece ends on a page, so every later one begins on one.)
        let end = ((src + at + piece) / PAGE * PAGE - src).min(len);
        pieces.push(Piece { src: src + at, dst: dst + at, len: end - at });
        at = end;
    }
    pieces
}

/// The announcing thread's large write shared with the helpers: whether it was (all of its bytes
/// are then in `dst`). False: too small, the switch off, no helper, or the helpers are at another
/// thread's write; nothing was written, and the caller copies as before. `again` is the caller's
/// fault-safe copy, for the pieces whose read faulted.
#[inline]
pub(super) fn share(src: usize, dst: *mut u8, len: usize, again: impl Fn(usize, *mut u8, usize)) -> bool {
    if len < LEAST || !on() || len < min_bytes() {
        return false;
    }
    share_with(shared(), src, dst, len, |src, dst, len| crate::safecopy::copy_known(src as *const u8, dst, len), again)
}

fn share_with(pool: &'static Pool, src: usize, dst: *mut u8, len: usize, copy: Copier, again: impl Fn(usize, *mut u8, usize)) -> bool {
    // Some four pieces a thread: a thread that is held up keeps the others waiting for one.
    let pieces = cut(src, dst as usize, len, (len / (4 * (pool.helpers + 1))).max(LEAST));
    let Some(landed) = pool.run(&pieces, copy) else { return false };
    for (p, _) in pieces.iter().zip(&landed.faulted).filter(|(_, faulted)| **faulted) {
        again(p.src, p.dst as *mut u8, p.len);
    }
    true
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Piece {
    src: usize,
    dst: usize,
    len: usize,
}

/// Whether two pieces write one byte ([`cut`] makes none that do).
#[cfg(test)]
fn overlapping(pieces: &[Piece]) -> bool {
    let mut spans: Vec<(usize, usize)> = pieces
        .iter()
        .filter(|p| p.len > 0)
        .map(|p| (p.dst, p.dst + p.len))
        .collect();
    spans.sort_unstable();
    spans.windows(2).any(|w| w[1].0 < w[0].1)
}

/// Whether two pieces read one page of title memory ([`cut`] makes none that do).
#[cfg(test)]
fn sharing_a_page(pieces: &[Piece]) -> bool {
    let mut pages: Vec<(usize, usize)> = pieces
        .iter()
        .filter(|p| p.len > 0)
        .map(|p| (p.src / PAGE, (p.src + p.len - 1) / PAGE))
        .collect();
    pages.sort_unstable();
    pages.windows(2).any(|w| w[1].0 <= w[0].1)
}

fn store_fence() {
    #[cfg(target_arch = "x86_64")]
    // SAFETY: a fence of this thread's own stores.
    unsafe {
        std::arch::x86_64::_mm_sfence();
    }
    #[cfg(not(target_arch = "x86_64"))]
    std::sync::atomic::fence(Ordering::SeqCst);
}

#[repr(align(64))]
struct Line<T>(T);

/// A write that landed: which pieces' reads faulted, and whether a helper copied any.
struct Landed {
    faulted: Vec<bool>,
    #[cfg_attr(not(test), allow(dead_code))]
    helped: bool,
}

struct Job {
    pieces: Vec<Piece>,
    next: Line<AtomicUsize>,
    done: Line<AtomicUsize>,
    faulted: Vec<AtomicBool>,
    helped: AtomicBool,
    copy: Copier,
    lock: Mutex<()>,
    landed: Condvar,
}

impl Job {
    fn work(&self, helper: bool) -> bool {
        let mut copied = 0;
        loop {
            let i = self.next.0.fetch_add(1, Ordering::Relaxed);
            let Some(p) = self.pieces.get(i) else { break };
            if !(self.copy)(p.src, p.dst as *mut u8, p.len) {
                self.faulted[i].store(true, Ordering::Relaxed);
            }
            copied += 1;
        }
        if copied == 0 {
            return false;
        }
        if helper {
            self.helped.store(true, Ordering::Relaxed);
        }
        store_fence();
        self.done.0.fetch_add(copied, Ordering::Release) + copied >= self.pieces.len()
    }

    fn finished(&self) -> bool {
        self.done.0.load(Ordering::Acquire) >= self.pieces.len()
    }

    fn tell_landed(&self) {
        let _held = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        self.landed.notify_all();
    }

    fn wait_landed(&self, spin: Duration) {
        let waiting = Instant::now();
        while !self.finished() {
            if waiting.elapsed() >= spin {
                let mut held = self.lock.lock().unwrap_or_else(|e| e.into_inner());
                while !self.finished() {
                    held = self
                        .landed
                        .wait_timeout(held, Duration::from_millis(1))
                        .unwrap_or_else(|e| e.into_inner())
                        .0;
                }
                return;
            }
            std::hint::spin_loop();
        }
    }
}

/// The helper threads, made at the first write shared; one write at a time.
struct Pool {
    helpers: usize,
    spin: Duration,
    threads: OnceLock<Vec<Thread>>,
    job: Mutex<Option<Arc<Job>>>,
    generation: AtomicUsize,
    busy: AtomicBool,
}

impl Pool {
    fn new(helpers: usize, spin: Duration) -> Self {
        Pool {
            helpers,
            spin,
            threads: OnceLock::new(),
            job: Mutex::new(None),
            generation: AtomicUsize::new(0),
            busy: AtomicBool::new(false),
        }
    }

    fn threads(&'static self) -> &'static [Thread] {
        self.threads.get_or_init(|| {
            let seen = self.generation.load(Ordering::Acquire);
            (0..self.helpers)
                .filter_map(|i| {
                    std::thread::Builder::new()
                        .name(format!("cmac-heapfeed-copy-{i}"))
                        .spawn(move || self.serve(seen))
                        .ok()
                        .map(|h| h.thread().clone())
                })
                .collect()
        })
    }

    fn serve(&'static self, mut seen: usize) {
        loop {
            let idle = Instant::now();
            while self.generation.load(Ordering::Acquire) == seen {
                if idle.elapsed() < self.spin {
                    std::hint::spin_loop();
                } else {
                    std::thread::park();
                }
            }
            seen = self.generation.load(Ordering::Acquire);
            let job = self.job.lock().unwrap_or_else(|e| e.into_inner()).clone();
            if let Some(job) = job
                && job.work(true)
            {
                job.tell_landed();
            }
        }
    }

    #[cfg(test)]
    fn has_helpers(&self) -> bool {
        self.helpers > 0
    }

    /// Copies every piece, this thread among the helpers; returns once all have landed. None, with
    /// nothing copied: no helper, or they are at another thread's write.
    fn run(&'static self, pieces: &[Piece], copy: Copier) -> Option<Landed> {
        let threads = self.threads();
        if threads.is_empty() || self.busy.swap(true, Ordering::Acquire) {
            return None;
        }
        let job = Arc::new(Job {
            pieces: pieces.to_vec(),
            next: Line(AtomicUsize::new(0)),
            done: Line(AtomicUsize::new(0)),
            faulted: pieces.iter().map(|_| AtomicBool::new(false)).collect(),
            helped: AtomicBool::new(false),
            copy,
            lock: Mutex::new(()),
            landed: Condvar::new(),
        });
        *self.job.lock().unwrap_or_else(|e| e.into_inner()) = Some(job.clone());
        self.generation.fetch_add(1, Ordering::Release);
        for t in threads {
            t.unpark();
        }
        job.work(false);
        job.wait_landed(self.spin);
        *self.job.lock().unwrap_or_else(|e| e.into_inner()) = None;
        self.busy.store(false, Ordering::Release);
        Some(Landed {
            faulted: job
                .faulted
                .iter()
                .map(|f| f.load(Ordering::Relaxed))
                .collect(),
            helped: job.helped.load(Ordering::Relaxed),
        })
    }
}

fn shared() -> &'static Pool {
    static POOL: OnceLock<Pool> = OnceLock::new();
    POOL.get_or_init(|| {
        let helpers = crate::lmbsmall::number("CMAC_HEAPFEED_FAST_COPY_THREADS", DEFAULT_HELPERS, 0, MOST_HELPERS);
        let spin = crate::lmbsmall::number("CMAC_HEAPFEED_FAST_COPY_SPIN_US", DEFAULT_SPIN_US, 0, MOST_SPIN_US);
        Pool::new(helpers, Duration::from_micros(spin as u64))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const UNIT: usize = 64 << 10;

    fn plain_copy(src: usize, dst: *mut u8, len: usize) -> bool {
        // SAFETY: each test's pieces lie in its own buffers.
        unsafe { std::ptr::copy_nonoverlapping(src as *const u8, dst, len) };
        true
    }

    fn on_helper() -> bool {
        std::thread::current()
            .name()
            .is_some_and(|n| n.starts_with("cmac-heapfeed-copy"))
    }

    static HELPER_STARTED: AtomicUsize = AtomicUsize::new(0);
    static HELPER_LANDED: AtomicUsize = AtomicUsize::new(0);
    static RELEASED: AtomicBool = AtomicBool::new(false);

    fn until(what: &str, done: impl Fn() -> bool) {
        let waiting = Instant::now();
        while !done() {
            assert!(waiting.elapsed() < Duration::from_secs(10), "{what}");
            std::hint::spin_loop();
        }
    }

    fn helper_held_on_a_latch(src: usize, dst: *mut u8, len: usize) -> bool {
        if on_helper() {
            HELPER_STARTED.fetch_add(1, Ordering::SeqCst);
            until("the latch was never released", || {
                RELEASED.load(Ordering::SeqCst)
            });
            plain_copy(src, dst, len);
            HELPER_LANDED.fetch_add(1, Ordering::SeqCst);
            return true;
        }
        until("no helper took a piece", || {
            HELPER_STARTED.load(Ordering::SeqCst) > 0
        });
        plain_copy(src, dst, len)
    }

    fn leaked(helpers: usize) -> &'static Pool {
        Box::leak(Box::new(Pool::new(helpers, Duration::from_micros(50))))
    }

    fn noise(len: usize, seed: u64) -> Vec<u8> {
        let mut x = seed | 1;
        (0..len)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x as u8
            })
            .collect()
    }

    fn pieces_over(src: &[u8], dst: &mut [u8], seed: u64) -> Vec<Piece> {
        let mut x = seed | 1;
        let mut next = |most: usize| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x as usize) % most
        };
        let mut out = Vec::new();
        let mut at = 0;
        while at < src.len() {
            let gap = next(97);
            let len = (1 + next(3 * UNIT + 4099)).min(src.len().saturating_sub(at + gap));
            if len == 0 {
                break;
            }
            let from = at + gap;
            out.push(Piece {
                src: src.as_ptr() as usize + from,
                dst: dst.as_mut_ptr() as usize + from,
                len,
            });
            at = from + len;
        }
        out
    }

    fn serial(pieces: &[Piece]) {
        for p in pieces {
            plain_copy(p.src, p.dst as *mut u8, p.len);
        }
    }

    static POISON: AtomicUsize = AtomicUsize::new(usize::MAX);

    fn poisoned_copy(src: usize, dst: *mut u8, len: usize) -> bool {
        let poison = POISON.load(Ordering::SeqCst);
        plain_copy(src, dst, len) && !(src..src + len).contains(&poison)
    }

    #[test]
    fn each_piece_that_faults_is_reported_and_only_that_one() {
        let src = noise(16 * UNIT, 11);
        for helpers in [1, 2, 4] {
            let pool = leaked(helpers);
            let mut dst = vec![0u8; src.len()];
            let pieces: Vec<Piece> = (0..16)
                .map(|i| Piece {
                    src: src.as_ptr() as usize + i * UNIT,
                    dst: dst.as_mut_ptr() as usize + i * UNIT,
                    len: UNIT,
                })
                .collect();
            for at in [0, 7 * UNIT + 1, 16 * UNIT - 1] {
                POISON.store(src.as_ptr() as usize + at, Ordering::SeqCst);
                let faulted = pool.run(&pieces, poisoned_copy).map(|l| l.faulted);
                POISON.store(usize::MAX, Ordering::SeqCst);
                let want: Vec<bool> = (0..16).map(|i| i == at / UNIT).collect();
                assert_eq!(faulted, Some(want), "helpers {helpers}: fault at {at}");
            }
            assert_eq!(
                pool.run(&pieces, poisoned_copy).map(|l| l.faulted),
                Some(vec![false; 16])
            );
        }
    }

    #[test]
    fn a_pool_without_helpers_shares_nothing_and_copies_nothing() {
        let src = noise(4 * UNIT, 3);
        let mut dst = vec![0u8; src.len()];
        let pieces = pieces_over(&src, &mut dst, 5);
        assert!(!leaked(0).has_helpers() && leaked(2).has_helpers());
        assert!(leaked(0).run(&pieces, plain_copy).is_none());
        assert!(dst.iter().all(|&b| b == 0));
    }

    #[test]
    fn overlapping_finds_any_two_pieces_writing_one_byte() {
        let p = |src: usize, dst: usize, len: usize| Piece { src, dst, len };
        assert!(!overlapping(&[]));
        assert!(!overlapping(&[
            p(0, 5000, 100),
            p(0, 4000, 1000),
            p(9, 5100, 1)
        ]));
        assert!(!overlapping(&[p(0, 5000, 100), p(0, 5050, 0)]));
        assert!(overlapping(&[p(0, 5000, 100), p(7, 4000, 1001)]));
        assert!(overlapping(&[p(0, 5000, 100), p(0, 5000, 100)]));
        assert!(overlapping(&[
            p(0, 9000, 1),
            p(0, 5000, 100),
            p(100, 5099, 3)
        ]));
    }

    #[test]
    fn sharing_a_page_finds_any_two_pieces_reading_one_source_page() {
        let p = |src: usize, len: usize| Piece { src, dst: 0, len };
        assert!(!sharing_a_page(&[]));
        assert!(!sharing_a_page(&[
            p(2 * PAGE, PAGE),
            p(0, 2 * PAGE),
            p(3 * PAGE, 1)
        ]));
        assert!(!sharing_a_page(&[p(0, PAGE), p(PAGE - 1, 0)]));
        assert!(sharing_a_page(&[p(0, PAGE + 1), p(2 * PAGE - 1, 1)]));
        assert!(sharing_a_page(&[
            p(5 * PAGE, 10),
            p(0, 1),
            p(5 * PAGE + 10, 1)
        ]));
        assert!(sharing_a_page(&[p(7, 1), p(7, 1)]));
    }

    #[test]
    fn pool_copy_is_byte_identical_to_serial_copy() {
        let src = noise(5 << 20, 0x5eed);
        for helpers in [1, 3] {
            let pool = leaked(helpers);
            for seed in 1..6u64 {
                let mut want = vec![0xa5u8; src.len()];
                let mut got = vec![0xa5u8; src.len()];
                serial(&pieces_over(&src, &mut want, seed));
                let pieces = pieces_over(&src, &mut got, seed);
                assert_eq!(
                    pool.run(&pieces, plain_copy).map(|l| l.faulted),
                    Some(vec![false; pieces.len()])
                );
                assert!(
                    want == got,
                    "helpers {helpers} seed {seed}: bytes differ from the serial copy"
                );
            }
        }
    }

    #[test]
    fn run_returns_only_after_helpers_land_their_pieces() {
        let pool = leaked(3);
        let src: &'static [u8] = noise(32 * UNIT, 7).leak();
        for round in 0..3 {
            HELPER_STARTED.store(0, Ordering::SeqCst);
            HELPER_LANDED.store(0, Ordering::SeqCst);
            RELEASED.store(false, Ordering::SeqCst);
            let dst: &'static mut [u8] = vec![0u8; src.len()].leak();
            let pieces: Vec<Piece> = (0..32)
                .map(|i| Piece {
                    src: src.as_ptr() as usize + i * UNIT,
                    dst: dst.as_mut_ptr() as usize + i * UNIT,
                    len: UNIT,
                })
                .collect();
            let returned = Arc::new(AtomicBool::new(false));
            let watcher = {
                let returned = returned.clone();
                std::thread::spawn(move || {
                    until("no helper took a piece", || {
                        HELPER_STARTED.load(Ordering::SeqCst) > 0
                    });
                    std::thread::sleep(Duration::from_millis(50));
                    let early = returned.load(Ordering::SeqCst);
                    RELEASED.store(true, Ordering::SeqCst);
                    early
                })
            };
            let landed = pool.run(&pieces, helper_held_on_a_latch);
            returned.store(true, Ordering::SeqCst);
            let early = watcher.join().expect("the watcher panicked");
            let started = HELPER_STARTED.load(Ordering::SeqCst);
            until("a held helper never landed", || {
                HELPER_LANDED.load(Ordering::SeqCst) == started
            });
            assert!(
                !early,
                "round {round}: run returned while a helper held a piece"
            );
            assert!(landed.is_some_and(|l| l.helped));
            assert!(dst[..] == src[..], "round {round}: bytes differ");
        }
    }

    #[test]
    fn concurrent_batches_each_copy_all_their_bytes() {
        let pool = leaked(2);
        let src = Arc::new(noise(2 << 20, 99));
        let handles: Vec<_> = (0..6u64)
            .map(|seed| {
                let src = src.clone();
                std::thread::spawn(move || {
                    for round in 0..20u64 {
                        let mut want = vec![0u8; src.len()];
                        let mut got = vec![0u8; src.len()];
                        serial(&pieces_over(&src, &mut want, seed * 31 + round));
                        let pieces = pieces_over(&src, &mut got, seed * 31 + round);
                        match pool.run(&pieces, plain_copy) {
                            Some(landed) => assert!(landed.faulted.iter().all(|&f| !f)),
                            None => serial(&pieces),
                        }
                        assert!(want == got, "batch {seed}/{round} differs");
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().expect("a batch thread panicked");
        }
    }

    #[test]
    fn a_write_is_cut_at_the_titles_pages_and_every_byte_is_in_one_piece() {
        for (src, len) in [(7 * PAGE, 5 << 20), (7 * PAGE + 123, (5 << 20) + 77), (PAGE - 1, 3 * UNIT), (9, 10), (PAGE, 0)] {
            for piece in [1, UNIT, 3 * UNIT + 1] {
                let pieces = cut(src, 0x9000_0010, len, piece);
                assert!(!sharing_a_page(&pieces) && !overlapping(&pieces), "{src:#x}+{len:#x} by {piece:#x}");
                let mut at = 0;
                for p in &pieces {
                    assert!(p.len > 0);
                    assert_eq!((p.src, p.dst), (src + at, 0x9000_0010 + at), "in order, none left out");
                    at += p.len;
                }
                assert_eq!(at, len);
            }
        }
    }

    static FAULT_AT: AtomicUsize = AtomicUsize::new(usize::MAX);

    fn faulting_copy(src: usize, dst: *mut u8, len: usize) -> bool {
        if (src..src + len).contains(&FAULT_AT.load(Ordering::SeqCst)) {
            // (A fault may leave part of the piece written.)
            plain_copy(src, dst, len / 2);
            return false;
        }
        plain_copy(src, dst, len)
    }

    #[test]
    fn a_shared_write_holds_the_bytes_of_a_plain_one_and_a_faulted_piece_is_read_again() {
        let src = noise((3 << 20) + 511, 41);
        FAULT_AT.store(src.as_ptr() as usize + 2 * UNIT + 5, Ordering::SeqCst);
        let mut got = vec![0u8; src.len()];
        let redone = std::cell::Cell::new(0);
        let shared = share_with(leaked(2), src.as_ptr() as usize, got.as_mut_ptr(), src.len(), faulting_copy, |src, dst, len| {
            redone.set(redone.get() + 1);
            plain_copy(src, dst, len);
        });
        assert!(shared && got == src);
        assert_eq!(redone.get(), 1, "the one piece, and no other");
        // With no helper nothing is written and the caller is told to copy.
        let mut none = vec![0u8; src.len()];
        let nothing = |_: usize, _: *mut u8, _: usize| panic!("nothing to read again");
        assert!(!share_with(leaked(0), src.as_ptr() as usize, none.as_mut_ptr(), src.len(), plain_copy, nothing));
        assert!(none.iter().all(|&b| b == 0));
    }
}
