//! Whether asking the kernel which pages were written (`GetWriteWatch` with
//! its reset) gets faster when a submission's askings are split over several
//! threads at the same instant, or whether the calls wait for each other in
//! the kernel (2026-12-14, the fps plan's step 0.2; it decides `MUD_ASK_SPLIT`).
//!
//! Run by hand on the PC in question (it is no check):
//! `cargo test -p mudskipper-gpu --release --test ask_split_bench -- --ignored --nocapture`
//!
//! The shape is a heavy frame's, as the line asks it: one write-watched
//! reservation of 2 GiB, every page made resident first; 64 ranges of 32 MiB
//! asked a round (a frame asks some 2.1 GB in 65 kernel askings); 7,000 pages
//! written between rounds, half alone at random, half in runs of 16 (the
//! title writes some 7,000 a frame). The ranges are dealt to 1-6 threads that
//! wait at a barrier and ask at once, as the line's helpers would at its turn.
//! Each case also runs with 16 threads of the process busy writing memory of
//! their own, since a reset's processor flush goes to every processor running
//! the process.
#![cfg(windows)]

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Barrier};
use std::time::{Duration, Instant};

use windows_sys::Win32::System::Memory::{
    GetWriteWatch, MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree,
};

/// `MEM_WRITE_WATCH` (not in the bindings used here).
const MEM_WRITE_WATCH: u32 = 0x0020_0000;
const PAGE: usize = 4096;
const SIZE: usize = 2 << 30;
const RANGES: usize = 64;
const RANGE: usize = SIZE / RANGES;
const ROUNDS: usize = 120;

/// A write-watched reservation, released on drop.
struct Watched(usize);

impl Watched {
    fn new() -> Watched {
        // SAFETY: a fresh reservation of our own.
        let at = unsafe { VirtualAlloc(std::ptr::null(), SIZE, MEM_RESERVE | MEM_COMMIT | MEM_WRITE_WATCH, PAGE_READWRITE) };
        assert!(!at.is_null(), "no write-watched memory");
        let at = at as usize;
        for page in (0..SIZE).step_by(PAGE) {
            // SAFETY: committed memory of ours.
            unsafe { ((at + page) as *mut u8).write_volatile(1) };
        }
        Watched(at)
    }
}

impl Drop for Watched {
    fn drop(&mut self) {
        // SAFETY: the reservation made in `new`.
        unsafe { VirtualFree(self.0 as *mut _, 0, MEM_RELEASE) };
    }
}

/// Asks about range `r` of `base`, with the reset; the pages found.
fn ask(base: usize, r: usize, found: &mut [usize]) -> usize {
    let mut count = found.len();
    let mut granularity = 0;
    // SAFETY: the answer buffer holds `count` entries; the range lies in the reservation.
    let failed = unsafe {
        GetWriteWatch(1, (base + r * RANGE) as *const _, RANGE, found.as_mut_ptr().cast(), &mut count, &mut granularity)
    } != 0;
    assert!(!failed, "the kernel refused the asking");
    count
}

struct Xor(u64);

impl Xor {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

/// The title's writes of a round: `alone` pages at random and `runs` runs of 16.
fn write_pages(base: usize, rng: &mut Xor, alone: usize, runs: usize) {
    let pages = SIZE / PAGE;
    for _ in 0..alone {
        let p = rng.next() as usize % pages;
        // SAFETY: inside the reservation.
        unsafe { ((base + p * PAGE) as *mut u64).write_volatile(rng.0) };
    }
    for _ in 0..runs {
        let p = rng.next() as usize % (pages - 16);
        for k in 0..16 {
            // SAFETY: inside the reservation.
            unsafe { ((base + (p + k) * PAGE) as *mut u64).write_volatile(rng.0) };
        }
    }
}

/// Busy threads of the process, each writing 64 MiB of its own.
struct Busy(Arc<AtomicBool>, Vec<std::thread::JoinHandle<()>>);

impl Busy {
    fn start(n: usize) -> Busy {
        let stop = Arc::new(AtomicBool::new(false));
        let threads = (0..n)
            .map(|i| {
                let stop = stop.clone();
                std::thread::spawn(move || {
                    let mut own = vec![0u8; 64 << 20];
                    let mut at = i * 4099;
                    while !stop.load(Ordering::Relaxed) {
                        at = (at + 4096 * 7 + 64) % own.len();
                        own[at] = own[at].wrapping_add(1);
                    }
                    std::hint::black_box(&own);
                })
            })
            .collect();
        Busy(stop, threads)
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
        for t in self.1.drain(..) {
            let _ = t.join();
        }
    }
}

/// One case: `threads` askers over `ROUNDS` rounds; per round the wall time
/// of all askings, and the sum of the time each asker spent in its calls.
fn case(base: usize, threads: usize, alone: usize, runs: usize) -> (Vec<Duration>, Vec<Duration>, u64) {
    let start = Arc::new(Barrier::new(threads));
    let done = Arc::new(Barrier::new(threads));
    let in_calls = Arc::new(AtomicU64::new(0));
    let found_total = Arc::new(AtomicU64::new(0));
    let quit = Arc::new(AtomicBool::new(false));
    let helpers: Vec<_> = (1..threads)
        .map(|w| {
            let (start, done, in_calls, found_total, quit) =
                (start.clone(), done.clone(), in_calls.clone(), found_total.clone(), quit.clone());
            std::thread::spawn(move || {
                let mut found = vec![0usize; RANGE / PAGE];
                loop {
                    start.wait();
                    if quit.load(Ordering::Relaxed) {
                        break;
                    }
                    let t = Instant::now();
                    let mut n = 0;
                    for r in (w..RANGES).step_by(threads) {
                        n += ask(base, r, &mut found);
                    }
                    in_calls.fetch_add(t.elapsed().as_nanos() as u64, Ordering::Relaxed);
                    found_total.fetch_add(n as u64, Ordering::Relaxed);
                    done.wait();
                }
            })
        })
        .collect();
    let mut found = vec![0usize; RANGE / PAGE];
    let mut rng = Xor(0x9E37_79B9_7F4A_7C15 ^ threads as u64);
    // Settle: everything asked once, so every round finds only its own writes.
    for r in 0..RANGES {
        ask(base, r, &mut found);
    }
    let (mut walls, mut sums) = (Vec::with_capacity(ROUNDS), Vec::with_capacity(ROUNDS));
    for _ in 0..ROUNDS {
        write_pages(base, &mut rng, alone, runs);
        in_calls.store(0, Ordering::Relaxed);
        start.wait();
        let began = Instant::now();
        let mut n = 0;
        for r in (0..RANGES).step_by(threads) {
            n += ask(base, r, &mut found);
        }
        in_calls.fetch_add(began.elapsed().as_nanos() as u64, Ordering::Relaxed);
        found_total.fetch_add(n as u64, Ordering::Relaxed);
        done.wait();
        walls.push(began.elapsed());
        sums.push(Duration::from_nanos(in_calls.load(Ordering::Relaxed)));
    }
    quit.store(true, Ordering::Relaxed);
    start.wait();
    for h in helpers {
        let _ = h.join();
    }
    (walls, sums, found_total.load(Ordering::Relaxed) / ROUNDS as u64)
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1e3
}

fn pct(mut v: Vec<Duration>, p: f64) -> f64 {
    v.sort_unstable();
    ms(v[((v.len() - 1) as f64 * p) as usize])
}

#[test]
#[ignore = "a benchmark, run by hand"]
fn ask_split_scaling() {
    let memory = Watched::new();
    for busy in [0usize, 16] {
        let _busy = (busy > 0).then(|| Busy::start(busy));
        if busy > 0 {
            std::thread::sleep(Duration::from_millis(200));
        }
        for (label, alone, runs) in [("nothing written", 0, 0), ("7,000 pages written", 3500, 219)] {
            let mut first = 0.0;
            for threads in [1usize, 2, 3, 4, 6] {
                let (walls, sums, found) = case(memory.0, threads, alone, runs);
                let median = pct(walls.clone(), 0.5);
                if threads == 1 {
                    first = median;
                }
                println!(
                    "busy {busy:>2}, {label:<20} threads {threads}: wall median {median:.3} ms, p90 {:.3} ms; in calls (sum) median {:.3} ms; found {found} a round; speed-up {:.2}x",
                    pct(walls, 0.9),
                    pct(sums, 0.5),
                    first / median,
                );
            }
        }
    }
}

/// Asks about range `r` of `base` without the reset, then resets what was
/// found: each run of neighbours with one call (`runs`), or the whole range
/// with one call where anything was found (`!runs`); the pages found.
fn ask_then_reset(base: usize, r: usize, found: &mut [usize], runs: bool) -> usize {
    use windows_sys::Win32::System::Memory::ResetWriteWatch;
    let mut count = found.len();
    let mut granularity = 0;
    let at = base + r * RANGE;
    // SAFETY: as in `ask`.
    let failed = unsafe { GetWriteWatch(0, at as *const _, RANGE, found.as_mut_ptr().cast(), &mut count, &mut granularity) } != 0;
    assert!(!failed, "the kernel refused the asking");
    if count == 0 {
        return 0;
    }
    if !runs {
        // SAFETY: the range lies in the reservation.
        unsafe { ResetWriteWatch(at as *const _, RANGE) };
        return count;
    }
    let mut i = 0;
    while i < count {
        let mut k = i + 1;
        while k < count && found[k] == found[k - 1] + PAGE {
            k += 1;
        }
        // SAFETY: pages the kernel just reported.
        unsafe { ResetWriteWatch(found[i] as *const _, (k - i) * PAGE) };
        i = k;
    }
    count
}

/// What a frame's asking costs on one thread by how the written pages are
/// reset, and by how they lie (alone or in runs of 16).
#[test]
#[ignore = "a benchmark, run by hand"]
fn ask_reset_ways() {
    let memory = Watched::new();
    let mut found = vec![0usize; RANGE / PAGE];
    for busy in [0usize, 16] {
        let _busy = (busy > 0).then(|| Busy::start(busy));
        if busy > 0 {
            std::thread::sleep(Duration::from_millis(200));
        }
        for (label, alone, runs) in [("7,000 alone", 7000, 0), ("7,000 in runs of 16", 0, 437), ("half and half", 3500, 219)] {
            for (way, kind) in [("reset in the asking", 0), ("asked, runs reset", 1), ("asked, range reset", 2)] {
                let mut rng = Xor(0x2545_F491_4F6C_DD1D);
                for r in 0..RANGES {
                    ask(memory.0, r, &mut found);
                }
                let mut times = Vec::with_capacity(ROUNDS / 2);
                for _ in 0..ROUNDS / 2 {
                    write_pages(memory.0, &mut rng, alone, runs);
                    let began = Instant::now();
                    for r in 0..RANGES {
                        match kind {
                            0 => ask(memory.0, r, &mut found),
                            1 => ask_then_reset(memory.0, r, &mut found, true),
                            _ => ask_then_reset(memory.0, r, &mut found, false),
                        };
                    }
                    times.push(began.elapsed());
                }
                println!("busy {busy:>2}, {label:<20} {way:<20}: median {:.3} ms, p90 {:.3} ms", pct(times.clone(), 0.5), pct(times, 0.9));
            }
        }
    }
}

/// Whether an asking is slow beside busy threads for the processor (the
/// asker on a slow core, or sharing one) or in the kernel: one thread asks
/// at "highest" on the fast cores (logical processors 0-15 of an i9-14900KF)
/// against at "normal" anywhere, beside 16 busy threads on any processor
/// and beside 16 busy threads kept on the slow cores (16-31).
#[test]
#[ignore = "a benchmark, run by hand"]
fn ask_beside_busy_threads() {
    use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadAffinityMask, SetThreadPriority};
    let memory = Watched::new();
    let mut found = vec![0usize; RANGE / PAGE];
    let all = (1usize << std::thread::available_parallelism().map_or(32, std::num::NonZeroUsize::get).min(63)) - 1;
    for busy_on_slow in [false, true] {
        let busy = Busy::start(16);
        if busy_on_slow {
            // (Each busy thread asks for itself: the affinity is set through their handles.)
            use std::os::windows::io::AsRawHandle;
            for t in &busy.1 {
                // SAFETY: a live thread of ours.
                unsafe { SetThreadAffinityMask(t.as_raw_handle(), all & !0xFFFF) };
            }
        }
        std::thread::sleep(Duration::from_millis(200));
        for (way, fast) in [("normal, anywhere", false), ("highest, fast cores", true)] {
            // SAFETY: this thread's own pseudo handle.
            unsafe {
                SetThreadAffinityMask(GetCurrentThread(), if fast { 0xFFFF } else { all });
                SetThreadPriority(GetCurrentThread(), if fast { 2 } else { 0 });
            }
            for (label, alone, runs) in [("nothing written", 0, 0), ("7,000 pages written", 3500, 219)] {
                let mut rng = Xor(0x2545_F491_4F6C_DD1D);
                for r in 0..RANGES {
                    ask(memory.0, r, &mut found);
                }
                let mut times = Vec::with_capacity(ROUNDS / 2);
                for _ in 0..ROUNDS / 2 {
                    write_pages(memory.0, &mut rng, alone, runs);
                    let began = Instant::now();
                    for r in 0..RANGES {
                        ask(memory.0, r, &mut found);
                    }
                    times.push(began.elapsed());
                }
                println!(
                    "16 busy {}, asker {way:<20} {label:<20}: median {:.3} ms, p90 {:.3} ms",
                    if busy_on_slow { "on the slow cores" } else { "anywhere        " },
                    pct(times.clone(), 0.5),
                    pct(times, 0.9)
                );
            }
        }
        // SAFETY: as above.
        unsafe {
            SetThreadAffinityMask(GetCurrentThread(), all);
            SetThreadPriority(GetCurrentThread(), 0);
        }
        drop(busy);
    }
}
