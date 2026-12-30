//! Ours beside the title's own functions, over the same random and odd input: the same result, bit for bit in an
//! optimised build; and how long each takes, alone and on eight threads.
//!
//! The title's run from the game's file, laid out in memory as its sections say, not relocated and not bound: they call
//! nothing outside it. Nothing of the game is started. Not run with the other tests, for that file is needed:
//!
//! ```text
//! set CMAC_OCCLUSION_VERIFY_EXE=<the game's executable, build 1.0.2.1>
//! cargo test -p cmac --locked titles -- --ignored --nocapture
//! ```

use std::sync::{Barrier, OnceLock};
use std::time::{Duration, Instant};

use super::jobs::{ROW, WAITING, done};
use super::keys::at_time;
use super::length::{Curve, length};

#[link(name = "kernel32")]
unsafe extern "system" {
    fn VirtualAlloc(at: *const u8, len: usize, kind: u32, protect: u32) -> *mut u8;
    fn GetCurrentThread() -> isize;
    fn SetThreadAffinityMask(thread: isize, mask: usize) -> usize;
}

/// The game's file in memory: where, and how large. A new one each time, never given back.
pub(super) fn map() -> (usize, usize) {
    let path = std::env::var_os("CMAC_OCCLUSION_VERIFY_EXE").expect("CMAC_OCCLUSION_VERIFY_EXE names the game's executable");
    let file = std::fs::read(path).expect("the game's file cannot be read");
    let word = |at: usize| u32::from_le_bytes(file[at..at + 4].try_into().unwrap()) as usize;
    let half = |at: usize| word(at) & 0xFFFF;
    let pe = word(0x3C);
    let size = word(pe + 0x50);
    // SAFETY: new memory, reserved and committed (0x3000), to read, write and run (0x40).
    let base = unsafe { VirtualAlloc(std::ptr::null(), size, 0x3000, 0x40) };
    assert!(!base.is_null(), "no memory for the image ({size} bytes)");
    let sections = pe + 24 + half(pe + 20);
    for at in (0..half(pe + 6)).map(|n| sections + 40 * n) {
        let (long, rva, in_file, from) = (word(at + 8), word(at + 12), word(at + 16), word(at + 20));
        let bytes = &file[from..from + in_file.min(long)];
        assert!(rva + bytes.len() <= size);
        // SAFETY: inside the memory above.
        unsafe { base.add(rva).copy_from_nonoverlapping(bytes.as_ptr(), bytes.len()) };
    }
    (base as usize, size)
}

/// Where the title's function of this name is, all of its code compared.
fn titles(name: &str) -> usize {
    static IMAGE: OnceLock<(usize, usize)> = OnceLock::new();
    let &(base, size) = IMAGE.get_or_init(map);
    let f = super::FUNCTIONS.iter().find(|f| f.name == name).unwrap();
    // SAFETY: the image is mapped there, and nobody writes to this one.
    if let Err(why) = unsafe { f.code(base, size) } {
        panic!("{name}: {why}");
    }
    base + f.rva
}

macro_rules! titles {
    ($name:literal as $is:ty) => {
        // SAFETY: the title's function, all of whose code was compared, which has these arguments.
        unsafe { std::mem::transmute::<usize, $is>(titles($name)) }
    };
}

type Length = unsafe extern "win64" fn(*const Curve, *mut [f32; 4], *const [f32; 4], *const [f32; 4]);
type Done = unsafe extern "win64" fn(*mut u8, i16);
type AtTime = unsafe extern "win64" fn(i32, *const u32, *const u16, u32, f32, *mut f32, *const u16, i32, i32);

/// Four numbers where the title wants them: at a multiple of 16.
#[repr(C, align(16))]
#[derive(Clone, Copy, Debug)]
struct Four([f32; 4]);

/// Numbers that look random and are the same in every run.
pub(super) struct Random(pub u64);

impl Random {
    pub(super) fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    pub(super) fn below(&mut self, end: usize) -> usize {
        (self.next() % end as u64) as usize
    }

    pub(super) fn between(&mut self, low: f32, high: f32) -> f32 {
        low + (high - low) * ((self.next() >> 40) as f32 / (1u64 << 24) as f32)
    }

    /// A number a function may not expect: none, endless, next to nothing, nought.
    fn odd(&mut self) -> f32 {
        const ODD: [f32; 14] = [
            f32::NAN,
            f32::INFINITY,
            f32::NEG_INFINITY,
            0.0,
            -0.0,
            1e-40,
            -3e-42,
            f32::MIN_POSITIVE,
            f32::MAX,
            f32::MIN,
            1e-20,
            1e20,
            1.0,
            -1.0,
        ];
        ODD[self.below(ODD.len())]
    }
}

/// Whether both are the same bits. (In a build without optimisation what is no number may have others:
/// `recomp::negation_is_fused`; the engine places nothing there.)
fn same(a: &[f32], b: &[f32]) -> bool {
    let every_bit = crate::recomp::negation_is_fused();
    let one = |(a, b): (&f32, &f32)| a.to_bits() == b.to_bits() || (!every_bit && a.is_nan() && b.is_nan());
    a.len() == b.len() && a.iter().zip(b).all(one)
}

/// Runs `test` as threads begin, and as they do that take what is next to nothing for nought.
fn in_both_modes(mut test: impl FnMut()) {
    test();
    let mut plain = 0u32;
    // SAFETY (the two): the thread's own mode, which is put back.
    unsafe {
        std::arch::asm!("stmxcsr [{}]", in(reg) &mut plain);
        std::arch::asm!("ldmxcsr [{}]", in(reg) &(plain | 0x8040));
    }
    test();
    unsafe { std::arch::asm!("ldmxcsr [{}]", in(reg) &plain) };
}

/// Fewer in a build without optimisation, which takes long.
fn rounds(many: usize) -> usize {
    if cfg!(debug_assertions) { many / 20 } else { many }
}

/// A curve as a road has them, or with an odd number in it, or all of odd ones.
fn curve(random: &mut Random, kind: usize) -> Curve {
    let mut at = [(); 4].map(|()| random.between(-4000.0, 4000.0));
    let mut points = [(); 4].map(|()| {
        at = at.map(|v| v + random.between(-40.0, 40.0));
        at
    });
    match kind {
        1 => points[random.below(4)][random.below(4)] = random.odd(),
        2 => points = points.map(|p| p.map(|_| random.odd())),
        // All in one place.
        3 => points = [points[0]; 4],
        4 => points = points.map(|p| p.map(|v| v * 1e-21)),
        _ => {}
    }
    Curve { points, other: [0.0; 4], pieces: random.below(45) as i32 - 2 }
}

#[test]
#[ignore = "needs the game's file: CMAC_OCCLUSION_VERIFY_EXE"]
fn titles_length_is_ours() {
    let title = titles!("length" as Length);
    in_both_modes(|| {
        let mut random = Random(1);
        for round in 0..rounds(200_000) {
            let curve = curve(&mut random, round % 8);
            let mut ends = [(); 2].map(|()| match round % 11 {
                0 => [(); 4].map(|()| random.between(-0.5, 1.5)),
                1 => [random.odd(); 4],
                2 => [(); 4].map(|()| random.odd()),
                _ => [random.between(0.0, 1.0); 4],
            });
            if round % 3 == 0 {
                ends = [[0.0; 4], [1.0; 4]];
            }
            let ends = ends.map(Four);
            let (mut theirs, mut ours) = (Four([7.0; 4]), Four([9.0; 4]));
            // SAFETY: all of it is the test's.
            unsafe {
                title(&curve, &mut theirs.0, &ends[0].0, &ends[1].0);
                length(&curve, &mut ours.0, &ends[0].0, &ends[1].0);
            }
            assert!(same(&theirs.0, &ours.0), "{round}: {theirs:?} {ours:?}, {} pieces", curve.pieces);
        }
    });
}

#[repr(C, align(16))]
#[derive(Clone, PartialEq)]
struct Jobs([u8; 0x1B00]);

/// Rows for `jobs` jobs, of whose bits one in 2^`few` is set, at a multiple of 16.
fn rows(random: &mut Random, jobs: usize, few: u32) -> Vec<u128> {
    let word = |random: &mut Random| (0..few).fold(u64::MAX, |all, _| all & random.next());
    (0..jobs * ROW / 16).map(|_| u128::from(word(random)) << 64 | u128::from(word(random))).collect()
}

fn jobs(random: &mut Random, rows: &[u128]) -> Box<Jobs> {
    let mut jobs = Box::new(Jobs([0; 0x1B00]));
    jobs.0.fill_with(|| random.next() as u8);
    jobs.0[WAITING..WAITING + 8].copy_from_slice(&(rows.as_ptr() as usize).to_le_bytes());
    jobs
}

#[test]
#[ignore = "needs the game's file: CMAC_OCCLUSION_VERIFY_EXE"]
fn titles_jobs_are_ours() {
    let title = titles!("jobs" as Done);
    let mut random = Random(8);
    for few in 0..8 {
        let rows = rows(&mut random, 20, few);
        for _ in 0..rounds(400) {
            let mut theirs = jobs(&mut random, &rows);
            let mut ours = theirs.clone();
            for _ in 0..4 {
                let job = random.below(20) as i16;
                // SAFETY: all of it is the test's.
                unsafe {
                    title(theirs.0.as_mut_ptr(), job);
                    done(ours.0.as_mut_ptr(), job);
                }
                assert!(theirs == ours, "one of {few}, job {job}");
            }
        }
    }
}

/// Puts the lowest `bits` of `value` at bit `at`.
fn put(words: &mut [u32], at: usize, bits: usize, value: u32) {
    for bit in 0..bits {
        words[(at + bit) >> 5] |= (value >> bit & 1) << ((at + bit) & 31);
    }
}

/// Adds a track of `keys` keys, whose differences have up to `most` bits.
fn track(random: &mut Random, words: &mut Vec<u32>, keys: usize, most: usize) {
    let parts = keys.div_ceil(64);
    let first_bits = random.below(33);
    let mut widths = Vec::new();
    let mut begins = vec![0];
    for _ in 0..parts {
        // (A part of which nothing differs is one the title passes by.)
        let most = if random.below(6) == 0 { 0 } else { most };
        widths.push([(); 8].map(|()| random.below(most + 1)));
        begins.push(begins.last().unwrap() + widths.last().unwrap().iter().sum::<usize>());
    }
    let all = begins[parts];
    let begin_bits = 32 - (all as u32).leading_zeros() as usize + random.below(3);
    let head = 128 + parts * (begin_bits + first_bits + 8) + all;
    let rows = all / 32 + 2;
    let mut one = vec![0u32; head / 32 + 3];
    for part in 0..parts {
        put(&mut one, 128 + part * begin_bits, begin_bits, begins[part] as u32);
        put(&mut one, 128 + parts * begin_bits + part * first_bits, first_bits, random.next() as u32);
        let mut at = 128 + parts * (begin_bits + first_bits) + part * 8 + begins[part];
        for width in widths[part] {
            at += width;
            put(&mut one, at, 1, 1);
            at += 1;
        }
    }
    one.extend((0..rows * 8).map(|_| random.next() as u32));
    one[0] = one.len() as u32;
    one[1] = (begin_bits | first_bits << 8 | rows << 16) as u32;
    one[2] = random.between(-0.01, 0.01).to_bits();
    one[3] = random.between(-3.0, 3.0).to_bits();
    words.extend(one);
}

struct Tracks {
    count: usize,
    keys: usize,
    words: Vec<u32>,
    names: Vec<u16>,
    places: Vec<u16>,
}

impl Tracks {
    fn new(random: &mut Random, count: usize, keys: usize, most: usize) -> Self {
        let mut words = Vec::new();
        (0..count).for_each(|_| track(random, &mut words, keys, most));
        // (What the title reads ahead is of nobody.)
        words.extend([0; 16]);
        let names = (0..count).map(|_| random.below(count * 4) as u16).collect();
        let places = (0..count).map(|_| random.below(count) as u16 * 4).collect();
        Self { count, keys, words, names, places }
    }

    fn at(&self, f: AtTime, key: u32, part: f32, out: &mut [Four], leave_out: i32) {
        assert!(out.len() >= self.count);
        let (words, names, places) = (self.words.as_ptr(), self.names.as_ptr(), self.places.as_ptr());
        let out = out.as_mut_ptr().cast();
        // SAFETY: all of it is the test's.
        unsafe { f(self.count as i32, words, names, key, part, out, places, self.keys as i32, leave_out) };
    }
}

#[test]
#[ignore = "needs the game's file: CMAC_OCCLUSION_VERIFY_EXE"]
fn titles_keys_are_ours() {
    let title = titles!("keys" as AtTime);
    in_both_modes(|| {
        let mut random = Random(14);
        for round in 0..rounds(8000) {
            let keys = 1 + random.below(400);
            let count = random.below(12);
            let tracks = Tracks::new(&mut random, count, keys, [4, 12, 25, 31][round % 4]);
            for _ in 0..8 {
                let key = random.below(keys) as u32;
                let part = if random.below(20) == 0 { random.odd() } else { random.between(0.0, 1.0) };
                let leave_out = random.below(24) as i32 * 4;
                let (mut theirs, mut ours) = ([Four([7.0; 4]); 12], [Four([7.0; 4]); 12]);
                tracks.at(title, key, part, &mut theirs, leave_out);
                tracks.at(at_time, key, part, &mut ours, leave_out);
                let (theirs, ours) = (theirs.map(|v| v.0), ours.map(|v| v.0));
                assert!(same(theirs.as_flattened(), ours.as_flattened()), "{round}, key {key} of {keys}:\n{theirs:?}\n{ours:?}");
            }
        }
    });
}

/// Where a call of the title's goes to ours as in the engine: a jump at the title's place, and the one it leads to where
/// ours is out of its reach.
fn jumped(ours: usize) -> usize {
    // SAFETY: a page of the test's own, to read, write and run (0x40), which is never given back.
    unsafe {
        let page = VirtualAlloc(std::ptr::null(), 0x1000, 0x3000, 0x40);
        assert!(!page.is_null());
        page.copy_from_nonoverlapping([0xE9, 0x3B, 0, 0, 0].as_ptr(), 5);
        page.add(0x40).copy_from_nonoverlapping([0xFF, 0x25, 0, 0, 0, 0].as_ptr(), 6);
        page.add(0x46).cast::<usize>().write_unaligned(ours);
        page as usize
    }
}

macro_rules! ours {
    ($ours:path as $is:ty) => {
        // SAFETY: it leads to ours, which has these arguments.
        unsafe { std::mem::transmute::<usize, $is>(jumped($ours as *const () as usize)) }
    };
}

/// Says how many nanoseconds a call of the title's takes and one of ours by way of the jumps: alone, the best of many
/// rounds; and on eight threads at once, a core each, the middle of theirs. `make` makes what runs `calls` calls of the
/// title's (`false`) or of ours (`true`).
fn time<R: FnMut(bool)>(what: &str, calls: usize, make: impl Fn() -> R + Sync) {
    let run = |core: usize, at: usize| {
        // SAFETY: this thread's own; it ends after this, or is put elsewhere by the next.
        unsafe { SetThreadAffinityMask(GetCurrentThread(), 1 << core) };
        let mut run = make();
        let mut took = [Vec::new(), Vec::new()];
        let from = Instant::now();
        while from.elapsed() < Duration::from_millis(250) {
            for (took, ours) in took.iter_mut().zip([false, true]) {
                let from = Instant::now();
                run(ours);
                took.push(from.elapsed().as_secs_f64() * 1e9 / calls as f64);
            }
        }
        took.map(|mut took| {
            took.sort_by(f64::total_cmp);
            took[at * (took.len() - 1) / 2]
        })
    };
    let gate = Barrier::new(8);
    let [one, eight] = std::thread::scope(|s| {
        let one = s.spawn(|| run(14, 0)).join().unwrap();
        let (run, gate) = (&run, &gate);
        let all: Vec<_> = (0..8)
            .map(|core| {
                s.spawn(move || {
                    gate.wait();
                    run(core * 2, 1)
                })
            })
            .collect();
        let all: Vec<_> = all.into_iter().map(|t| t.join().unwrap()).collect();
        [one, [0, 1].map(|n| all.iter().map(|t| t[n]).sum::<f64>() / 8.0)]
    });
    let said = |[title, ours]: [f64; 2]| format!("{title:.1} to {ours:.1} ns, {:+.0} %", (ours / title - 1.0) * 100.0);
    println!("{what}: alone {}; eight threads {}", said(one), said(eight));
}

/// Says something only in an optimised build, on a processor of eight cores with two threads each.
#[test]
#[ignore = "needs the game's file (CMAC_OCCLUSION_VERIFY_EXE) and an optimised build"]
fn titles_timed() {
    let (title, own) = (titles!("length" as Length), ours!(length as Length));
    for pieces in [4, 10, 32] {
        time(&format!("length, {pieces} pieces"), 256, || {
            let mut random = Random(4);
            let curves: Vec<_> = (0..256).map(|_| Curve { pieces, ..curve(&mut random, 0) }).collect();
            move |ours| {
                let f = if ours { own } else { title };
                let (mut out, from, to) = (Four([0.0; 4]), Four([0.0; 4]), Four([1.0; 4]));
                for c in &curves {
                    // SAFETY (all below): all of it is the test's.
                    unsafe { f(c, &mut out.0, &from.0, &to.0) };
                }
                std::hint::black_box(out);
            }
        });
    }
    let (title, own) = (titles!("jobs" as Done), ours!(done as Done));
    // Few enough that they stay at hand, and more than do.
    for many in [16, 4000] {
        time(&format!("jobs, one of {many}"), 1024, || {
            let mut random = Random(9);
            let rows = rows(&mut random, many, 6);
            let mut jobs = jobs(&mut random, &rows);
            let which: Vec<_> = (0..1024).map(|_| random.below(many) as i16).collect();
            move |ours| {
                let _alive = &rows;
                let f = if ours { own } else { title };
                for &job in &which {
                    unsafe { f(jobs.0.as_mut_ptr(), job) };
                }
            }
        });
    }
    let (title, own) = (titles!("keys" as AtTime), ours!(at_time as AtTime));
    for (count, keys, sets) in [(8, 60, 16), (60, 60, 16), (60, 300, 200)] {
        time(&format!("keys, {count} tracks of {keys}, {sets} sets"), 400, || {
            let mut random = Random(15);
            let sets: Vec<_> = (0..sets).map(|_| Tracks::new(&mut random, count, keys, 9)).collect();
            let times: Vec<_> =
                (0..400).map(|n| (n % sets.len(), random.below(keys) as u32, random.between(0.0, 1.0))).collect();
            let mut out = [Four([0.0; 4]); 64];
            move |ours| {
                let f = if ours { own } else { title };
                for &(n, key, part) in &times {
                    sets[n].at(f, key, part, &mut out, 0);
                }
            }
        });
    }
}
