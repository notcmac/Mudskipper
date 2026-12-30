//! How often the title calls each of [`FUNCTIONS`], with how much, and how long it takes (`CMAC_FAST_TITLE=count`). The
//! title's own run as they are. Each thread counts for itself and adds its sums up now and then; one call in 61 is timed.

use std::cell::Cell;
use std::sync::Mutex;
use std::sync::atomic::{
    AtomicU64, AtomicUsize,
    Ordering::{Acquire, Relaxed},
};
use std::time::{Duration, Instant};

use super::{FUNCTIONS, Function, SWITCH};

const MANY: usize = FUNCTIONS.len();
/// What is counted of each: calls, how much they were asked for in all, calls timed and their cycles.
const CALLS: usize = 0;
const ASKED: usize = 1;
const TIMED: usize = 2;
const CYCLES: usize = 3;

/// One call in so many is timed.
const ONE_IN: u32 = 61;
/// A call longer than this (some 60 us) was taken off its processor: left out of the times.
const CUT: u64 = 1 << 18;
/// Calls a thread counts for itself before it adds them up.
const TOGETHER: u32 = 4096;
const EVERY: Duration = Duration::from_secs(60);

struct Mine {
    of: [[Cell<u64>; 4]; MANY],
    since: Cell<u32>,
}

thread_local! {
    static MINE: Mine = const { Mine { of: [const { [const { Cell::new(0) }; 4] }; MANY], since: Cell::new(0) } };
}

static TOTAL: [[AtomicU64; 4]; MANY] = [const { [const { AtomicU64::new(0) }; 4] }; MANY];
/// The title's functions as they were.
static ORIGINALS: [AtomicUsize; MANY] = [const { AtomicUsize::new(0) }; MANY];

fn cycles() -> u64 {
    // SAFETY: no precondition on x86-64.
    unsafe { std::arch::x86_64::_rdtsc() }
}

/// A call of function `n`, asked for `much`, run by `run`.
fn counted<R>(n: usize, much: i64, run: impl FnOnce() -> R) -> R {
    MINE.with(|mine| {
        let add = |what: usize, by: u64| mine.of[n][what].set(mine.of[n][what].get().wrapping_add(by));
        add(CALLS, 1);
        add(ASKED, much.max(0) as u64);
        let since = mine.since.get() + 1;
        mine.since.set(since);
        if since % ONE_IN != 0 {
            let result = run();
            if since >= TOGETHER {
                mine.since.set(0);
                over(mine);
            }
            return result;
        }
        let began = cycles();
        let result = run();
        let took = cycles().wrapping_sub(began);
        if took <= CUT {
            add(TIMED, 1);
            add(CYCLES, took);
        }
        result
    })
}

/// Adds the thread's sums up, and says once a minute what came together.
fn over(mine: &Mine) {
    for (total, mine) in TOTAL.iter().flatten().zip(mine.of.iter().flatten()) {
        total.fetch_add(mine.take(), Relaxed);
    }
    type Counts = [[u64; 4]; MANY];
    static SEEN: Mutex<Option<(Instant, u64, u64, Counts)>> = Mutex::new(None);
    let Ok(mut seen) = SEEN.try_lock() else { return };
    let now = || {
        let counts = TOTAL.each_ref().map(|of| of.each_ref().map(|n| n.load(Relaxed)));
        (Instant::now(), cycles(), cmac_hle::frames_begun(), counts)
    };
    let Some((at, cycles, frames, counts)) = seen.as_ref() else {
        *seen = Some(now());
        return;
    };
    if at.elapsed() < EVERY {
        return;
    }
    let is = now();
    let per_ns = is.1.wrapping_sub(*cycles) as f64 / (is.0 - *at).as_secs_f64() / 1e9;
    let since = std::array::from_fn(|n| std::array::from_fn(|what| is.3[n][what].wrapping_sub(counts[n][what])));
    tracing::info!("{}", line(&since, is.2.wrapping_sub(*frames).max(1) as f64, per_ns, clock()));
    *seen = Some(is);
}

/// Cycles the clock itself takes when it is asked twice.
fn clock() -> u64 {
    (0..64)
        .map(|_| {
            let began = cycles();
            cycles().wrapping_sub(began)
        })
        .min()
        .unwrap_or(0)
}

/// The line for `counts` over `frames` frames, on a processor of `per_ns` cycles in a nanosecond and a clock that takes
/// `clock` of them.
fn line(counts: &[[u64; 4]; MANY], frames: f64, per_ns: f64, clock: u64) -> String {
    let mut said = format!("fast title ({SWITCH}=count): per frame over {frames:.0} frames, all threads");
    for (f, of) in FUNCTIONS.iter().zip(counts) {
        let [calls, asked, timed, cycles] = of.map(|n| n as f64);
        let ns = (cycles / timed.max(1.0) - clock as f64).max(0.0) / per_ns;
        said += &format!(
            "; {}: {:.0} calls of {:.1}, {ns:.0} ns each, {:.3} ms",
            f.name,
            calls / frames,
            asked / calls.max(1.0),
            calls / frames * ns / 1e6
        );
    }
    said
}

/// A hook that counts function `$n`, whose arguments are these, and calls it as it was.
macro_rules! hook {
    ($n:literal, $much:expr, ($($a:ident: $t:ty),*) $(-> $r:ty)?) => {{
        unsafe extern "win64" fn hook($($a: $t),*) $(-> $r)? {
            type Is = unsafe extern "win64" fn($($t),*) $(-> $r)?;
            // SAFETY: a detour's copy of the function, stored before its hook can be reached, which has these arguments.
            let is = unsafe { std::mem::transmute::<usize, Is>(ORIGINALS[$n].load(Acquire)) };
            // SAFETY: called as the title does.
            counted($n, i64::from($much), || unsafe { is($($a),*) })
        }
        hook as *const () as usize
    }};
}

type At = *mut u8;

/// How many pieces the title's curve says.
///
/// # Safety
/// It is one.
unsafe fn pieces(curve: At) -> i32 {
    // SAFETY: by contract.
    unsafe { curve.add(0x50).cast::<i32>().read() }
}

/// The hook of function `n`. What it is asked for: pieces of a curve, triangles, one job, tracks, eights of balls.
fn hook(n: usize) -> usize {
    match n {
        // SAFETY (the two `pieces`): the title's curve.
        0 => hook!(0, unsafe { pieces(curve) }, (curve: At, out: At, from: At, to: At)),
        1 => hook!(1, names / 3, (picture: At, from: At, which: At, names: u32, corners: i32, behind: u8)),
        2 => hook!(2, 1_i32, (jobs: At, job: i16)),
        3 => hook!(
            3,
            tracks,
            (tracks: i32, track: At, names: At, key: u32, part: f32, out: At, places: At, keys: i32, leave_out: i32)
        ),
        4 => hook!(4, last.wrapping_sub(first), (names: At, far: At, have: u32, balls: At, first: u32, last: u32, place: At) -> u32),
        5 => hook!(5, many, (out: At, p0: At, p1: At, p2: At, p3: At, many: i32, place: At, nearest: At)),
        6 => hook!(6, many, (out: At, points: At, kind: i32, many: i32, place: At, nearest: At)),
        _ => hook!(7, unsafe { pieces(curve) }, (curve: At, far: At, out: At, at: At) -> u32),
    }
}

/// Puts the hook of function `n` in.
///
/// # Safety
/// As [`super::install`].
pub(super) unsafe fn place(n: usize, f: &Function, base: usize, size: usize) -> Result<(), String> {
    // SAFETY: by contract.
    unsafe { f.code(base, size)? };
    let at = base + f.rva;
    // SAFETY: a whole function of this exact build, compared just before; no title thread runs yet.
    unsafe { cmac_loader::detour_found(at, at + f.len, hook(n), &ORIGINALS[n]) }.map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calls_are_counted_and_one_in_so_many_is_timed() {
        for _ in 0..ONE_IN * 20 {
            assert_eq!(counted(3, 1, || 5), 5);
        }
        counted(1, -4, || ());
        MINE.with(|mine| {
            let of = |n: usize| mine.of[n].each_ref().map(Cell::get);
            let [calls, asked, timed, cycles] = of(3);
            assert_eq!((calls, asked), (u64::from(ONE_IN) * 20, u64::from(ONE_IN) * 20));
            assert!((15..=20).contains(&timed) && cycles > 0, "{timed} timed, {cycles} cycles");
            assert_eq!(of(1)[..2], [1, 0]);
        });
        // The hooks are by this order.
        let names = FUNCTIONS.map(|f| f.name);
        assert_eq!(names, ["length", "tiles", "jobs", "keys", "holding", "nearest", "nearest-of", "along"]);
    }

    #[test]
    fn the_line_says_what_a_frame_takes() {
        let mut counts = [[0; 4]; MANY];
        // 1,000 calls a frame of 10 pieces, 200 cycles and 40 of the clock each: 40 ns at 4 cycles a nanosecond.
        counts[0] = [2000, 20_000, 10, 2000];
        let said = line(&counts, 2.0, 4.0, 40);
        assert!(said.contains("; length: 1000 calls of 10.0, 40 ns each, 0.040 ms;"), "{said}");
        assert!(said.ends_with("along: 0 calls of 0.0, 0 ns each, 0.000 ms"), "{said}");
    }
}
