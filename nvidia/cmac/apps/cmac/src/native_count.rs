//! What the title does itself at a draw to send what has changed, counted (`CMAC_NATIVE_COUNT=1`, off; for measuring;
//! 2026-12-30).
//!
//! The title keeps bits of what was bound since the last draw. Before a draw it sends what they name: its light flush
//! tables and root arguments, its full flush all the rest and then the light one's part. A native step would read those
//! bits in place of the calls they lead to. That holds only if no table changes with its bit down, and pays only if
//! enough time goes there. Both are asked here; nothing of the title's is changed.
//!
//! What must be 0: `told_down`, a table sent with another handle than its list had while its bit was down, not being the
//! first of its list. `otherwise` and `other_layout` are the setters' side of it: tables left as they were though a slot
//! of theirs, or their pipeline's layout, is not what it was at their fill. The title leaves those alone too.
//!
//! A flush is either timed or looked at, by turns drawn at random: looking first would bring the title's lines into the
//! cache and make it look faster. Each thread counts for itself and adds its sums up now and then.

use std::cell::Cell;
use std::sync::atomic::{
    AtomicU64, AtomicUsize,
    Ordering::{Acquire, Relaxed},
};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use cmac_game::hooks::BoundViews;

const SWITCH: &str = "CMAC_NATIVE_COUNT";

/// The flushes of build 1.0.2.1, `fn(context, bits)` both: where they begin and with what. Eight pushes, the frame, the
/// first loads from the context.
const LIGHT: (usize, &[u8]) = (
    0x3_2130,
    &[
        0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x38, 0x48, 0x8B, 0xA9,
        0x28, 0x23, 0x01, 0x00, 0x48, 0x8B, 0xB9, 0xC8, 0x27, 0x01, 0x00,
    ],
);
const FULL: (usize, &[u8]) = (
    0x3_2520,
    &[
        0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xEC, 0x18, 0x03, 0x00, 0x00,
        0x4C, 0x8B, 0xB1, 0xC8, 0x27, 0x01, 0x00,
    ],
);
/// The first four pushes: what a detour displaces.
const DISPLACED: usize = 8;

/// In a context: its pipeline, and for each of the four tables the one made beforehand (0: none) and the handle the list
/// had last (0: none since it began).
const PIPELINE: usize = 0x1_2328;
const KEPT: usize = 0x3_2160;
const LAST: usize = 0x3_2180;
/// In a pipeline: each table's layout and root index (0xFF: none), and how many constants, root views and unordered root
/// views it takes.
const LAYOUTS: usize = 0x30;
const ROOTS: usize = 0x50;
const CONSTANTS: usize = 0x57;
const VIEWS: usize = 0x59;
const UNORDERED: usize = 0x5B;
/// The bits of table 0 (table `i`: shifted by `i`), of a new root signature, and of the root arguments above.
const TABLE: u64 = 0x1011;
const ROOT_SIGNATURE: u64 = 1 << 16;
const ROOT_VIEWS: u64 = 1 << 36;
const ROOT_UNORDERED: u64 = 1 << 37;
const ROOT_CONSTANTS: u64 = 1 << 38;

/// A sample longer than this (some 60 us) was taken off its processor: left out of the times.
const CUT: u64 = 1 << 18;
/// Flushes a thread counts for itself before it adds them up.
const TOGETHER: u32 = 2048;
const EVERY: Duration = Duration::from_secs(60);

#[derive(Clone, Copy)]
#[repr(usize)]
enum N {
    /// Flushes: light ones, light ones at the end of a full one, full ones.
    Light,
    Nested,
    Full,
    /// Light flushes looked at. Of their tables: sent with the bit up, as the first of a list with it down, once more
    /// with the same handle for a new root signature, and left alone.
    Looked,
    Raised,
    First,
    Again,
    Alone,
    /// Of the last two kinds: with another handle all the same (must be 0); those whose fill was seen, and of them bound
    /// otherwise by now, or under another layout.
    ToldDown,
    Known,
    Otherwise,
    OtherLayout,
    /// Root views and constants sent by them, in calls.
    Roots,
    /// Tables filled in a light flush, and on graphics contexts elsewhere (dispatches).
    Fills,
    FillsElsewhere,
    /// Flushes timed, and their cycles: light ones, of these the ones in a full one, the fills in them, full ones.
    TimedLight,
    TimedFull,
    LightCycles,
    NestedCycles,
    FillCycles,
    FullCycles,
    Cut,
}
const NAMED: usize = N::Cut as usize + 1;
/// Behind the counts above: how often each bit was up at a light flush, and at a full one.
const COUNTS: usize = NAMED + 128;

/// What a table held when its fill was seen.
#[derive(Clone, Copy)]
struct Filled {
    context: usize,
    frame: u64,
    handle: u64,
    layout: usize,
    bound: u64,
}

struct Mine {
    counts: [Cell<u64>; COUNTS],
    since: Cell<u32>,
    /// The draw between timing and looking.
    turn: Cell<u64>,
    in_full: Cell<bool>,
    in_light: Cell<bool>,
    /// Cycles of the fills in the light flush that runs.
    filling: Cell<u64>,
    filled: [Cell<Filled>; 4],
}

thread_local! {
    static MINE: Mine = const { Mine::new() };
}

static TOTAL: [AtomicU64; COUNTS] = [const { AtomicU64::new(0) }; COUNTS];
/// The light flush and the full one as they were.
static ORIGINALS: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
static BOUND: OnceLock<BoundViews> = OnceLock::new();

fn cycles() -> u64 {
    // SAFETY: no precondition on x86-64.
    unsafe { std::arch::x86_64::_rdtsc() }
}

/// # Safety
/// `at` is readable as a `T`.
#[inline(always)]
unsafe fn read<T: Copy>(at: usize) -> T {
    // SAFETY: by contract.
    unsafe { (at as *const T).read_unaligned() }
}

/// What the light flush will do with a table, by the title's own rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sent {
    /// No such table, or one of no entries.
    None,
    /// Filled (`fill`) or taken from the one made beforehand; `raised`: its bit is up, else it is the list's first.
    Changed { raised: bool, fill: bool },
    /// The handle the list had, sent once more or not at all.
    Same { again: bool },
}

/// # Safety
/// `context` is a context of the title's on the thread that records into it.
unsafe fn sent(context: usize, bits: u64, i: usize) -> Sent {
    // SAFETY: by contract, as the flush reads them.
    unsafe {
        let pipeline: usize = read(context + PIPELINE);
        if read::<u8>(pipeline + ROOTS + i) == 0xFF {
            return Sent::None;
        }
        let raised = bits >> i & TABLE != 0;
        if !raised && read::<u64>(context + LAST + i * 8) != 0 {
            return Sent::Same { again: bits & ROOT_SIGNATURE != 0 };
        }
        let fill = read::<u64>(context + KEPT + i * 8) == 0;
        if fill && read::<u16>(read::<usize>(pipeline + LAYOUTS + i * 8) + 8) == 0 {
            return Sent::None;
        }
        Sent::Changed { raised, fill }
    }
}

/// What stands in the slots a layout names, as one number: the objects by their address and the loose bytes' counts.
///
/// # Safety
/// As [`sent`]; `layout` is one the title fills a table of this context by.
unsafe fn bound(views: &BoundViews, context: usize, layout: usize) -> u64 {
    let mut sum = 0_u64;
    let mut take = |value: u64| sum = (sum.rotate_left(5) ^ value).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    // SAFETY: by contract, as the title's fill reads them.
    unsafe {
        let mut at = layout + 24;
        for (many, objects, loose) in [
            (11, views.shader, Some(views.shader_loose)),
            (13, views.unordered, None),
            (15, views.constant, Some(views.constant_loose)),
        ] {
            for _ in 0..read::<u8>(layout + many) {
                let slot = (read::<u32>(at) & 0x7FF) as usize;
                at += 4;
                take(read(context + objects + slot * 8));
                if let Some(loose) = loose {
                    take(u64::from(read::<u16>(context + loose + slot * 2)));
                }
            }
        }
    }
    sum
}

impl Mine {
    const fn new() -> Self {
        const NONE: Filled = Filled { context: 0, frame: 0, handle: 0, layout: 0, bound: 0 };
        Self {
            counts: [const { Cell::new(0) }; COUNTS],
            since: Cell::new(0),
            turn: Cell::new(0),
            in_full: Cell::new(false),
            in_light: Cell::new(false),
            filling: Cell::new(0),
            filled: [const { Cell::new(NONE) }; 4],
        }
    }

    fn add(&self, n: N, by: u64) {
        let c = &self.counts[n as usize];
        c.set(c.get().wrapping_add(by));
    }

    fn get(&self, n: N) -> u64 {
        self.counts[n as usize].get()
    }

    fn raised(&self, full: bool, mut bits: u64) {
        while bits != 0 {
            let c = &self.counts[NAMED + 64 * usize::from(full) + bits.trailing_zeros() as usize];
            c.set(c.get() + 1);
            bits &= bits - 1;
        }
    }

    /// Whether the flush that begins is timed (else looked at).
    fn timed(&self) -> bool {
        self.turn.get() >> 40 & 1 == 0
    }

    fn next_turn(&self) {
        self.turn.set(self.turn.get().wrapping_mul(0x5851_F42D_4C95_7F2D).wrapping_add(0x1405_7B7E_F767_814F));
    }

    /// The light flush, run by `run`.
    ///
    /// # Safety
    /// `context` and `bits` are the flush's own arguments, on its thread.
    unsafe fn light(&self, views: &BoundViews, frame: u64, context: usize, bits: u64, run: impl FnOnce() -> u64) -> u64 {
        let nested = self.in_full.get();
        if nested {
            self.add(N::Nested, 1);
        } else {
            self.add(N::Light, 1);
            self.raised(false, bits);
            self.next_turn();
        }
        self.in_light.set(true);
        let result = if self.timed() {
            self.filling.set(0);
            let began = cycles();
            let result = run();
            let took = cycles().wrapping_sub(began);
            if took > CUT {
                self.add(N::Cut, 1);
            } else {
                self.add(N::TimedLight, 1);
                self.add(N::LightCycles, took);
                self.add(N::FillCycles, self.filling.get());
                if nested {
                    self.add(N::NestedCycles, took);
                }
            }
            result
        } else {
            // SAFETY: by contract.
            unsafe { self.look(views, frame, context, bits, run) }
        };
        self.in_light.set(false);
        result
    }

    /// # Safety
    /// As [`Self::light`].
    unsafe fn look(&self, views: &BoundViews, frame: u64, context: usize, bits: u64, run: impl FnOnce() -> u64) -> u64 {
        self.add(N::Looked, 1);
        // SAFETY: by contract, all below: what the flush itself reads of its context and pipeline.
        unsafe {
            let pipeline: usize = read(context + PIPELINE);
            let layout = |i: usize| read::<usize>(pipeline + LAYOUTS + i * 8);
            let handle = |i: usize| read::<u64>(context + LAST + i * 8);
            let tables: [(Sent, u64); 4] = std::array::from_fn(|i| (sent(context, bits, i), handle(i)));
            for (i, &(table, had)) in tables.iter().enumerate() {
                match table {
                    Sent::None => {}
                    Sent::Changed { raised, .. } => self.add(if raised { N::Raised } else { N::First }, 1),
                    Sent::Same { again } => {
                        self.add(if again { N::Again } else { N::Alone }, 1);
                        let was = self.filled[i].get();
                        // (The handle of another frame can be another table's; one of this frame is this table's.)
                        if (was.context, was.frame, was.handle) == (context, frame, had) {
                            self.add(N::Known, 1);
                            if was.layout != layout(i) {
                                self.add(N::OtherLayout, 1);
                            } else if was.bound != bound(views, context, was.layout) {
                                self.add(N::Otherwise, 1);
                            }
                        }
                    }
                }
            }
            for (bit, many) in [(ROOT_VIEWS, VIEWS), (ROOT_UNORDERED, UNORDERED)] {
                if bits & bit != 0 {
                    self.add(N::Roots, u64::from(read::<u8>(pipeline + many)));
                }
            }
            if bits & ROOT_CONSTANTS != 0 && read::<u8>(pipeline + CONSTANTS) != 0 {
                self.add(N::Roots, 1);
            }
            let result = run();
            for (i, (table, had)) in tables.into_iter().enumerate() {
                match table {
                    Sent::Same { .. } if handle(i) != had => self.add(N::ToldDown, 1),
                    Sent::Changed { fill: true, .. } => {
                        let layout = layout(i);
                        self.filled[i].set(Filled { context, frame, handle: handle(i), layout, bound: bound(views, context, layout) });
                    }
                    _ => {}
                }
            }
            result
        }
    }

    /// The full flush, run by `run`.
    fn full(&self, bits: u64, run: impl FnOnce() -> u64) -> u64 {
        self.add(N::Full, 1);
        self.raised(true, bits);
        self.next_turn();
        self.in_full.set(true);
        let nested = self.get(N::NestedCycles);
        let began = cycles();
        let result = run();
        let took = cycles().wrapping_sub(began);
        self.in_full.set(false);
        if self.timed() && took <= CUT {
            self.add(N::TimedFull, 1);
            self.add(N::FullCycles, took - self.get(N::NestedCycles).wrapping_sub(nested).min(took));
        }
        result
    }

    /// A fill of a graphics context's table, run by `run`.
    fn fill(&self, run: impl FnOnce() -> u64) -> u64 {
        if !self.in_light.get() {
            self.add(N::FillsElsewhere, 1);
            return run();
        }
        self.add(N::Fills, 1);
        let began = cycles();
        let result = run();
        self.filling.set(self.filling.get() + cycles().wrapping_sub(began));
        result
    }

    /// After a flush that is not in another: adds the thread's sums up now and then.
    fn over(&self) {
        self.since.set(self.since.get() + 1);
        if self.since.get() < TOGETHER {
            return;
        }
        self.since.set(0);
        for (total, mine) in TOTAL.iter().zip(&self.counts) {
            match mine.take() {
                0 => {}
                n => {
                    total.fetch_add(n, Relaxed);
                }
            }
        }
        report();
    }
}

struct Seen {
    at: Instant,
    cycles: u64,
    frames: u64,
    counts: [u64; COUNTS],
}

/// Says what was counted since the last line, once [`EVERY`] has passed.
fn report() {
    static SEEN: Mutex<Option<Seen>> = Mutex::new(None);
    let Ok(mut seen) = SEEN.try_lock() else { return };
    let now = || Seen {
        at: Instant::now(),
        cycles: cycles(),
        frames: cmac_hle::frames_begun(),
        counts: std::array::from_fn(|n| TOTAL[n].load(Relaxed)),
    };
    let Some(was) = seen.as_ref() else {
        *seen = Some(now());
        return;
    };
    if was.at.elapsed() < EVERY {
        return;
    }
    let now = now();
    let frames = now.frames.wrapping_sub(was.frames).max(1) as f64;
    let per_ms = now.cycles.wrapping_sub(was.cycles) as f64 / (now.at - was.at).as_secs_f64() / 1000.0;
    let counts = std::array::from_fn(|n| now.counts[n].wrapping_sub(was.counts[n]));
    tracing::info!("{}", line(&counts, frames, per_ms));
    *seen = Some(now);
}

/// The line for `counts` over `frames` frames, on a processor of `per_ms` cycles in a millisecond.
fn line(counts: &[u64; COUNTS], frames: f64, per_ms: f64) -> String {
    let of = |n: N| counts[n as usize] as f64;
    let flushes = of(N::Light) + of(N::Nested);
    // Of the flushes looked at or timed, for all of them, a frame.
    let looked = |n: N| of(n) * flushes / of(N::Looked).max(1.0) / frames;
    let light = |n: N| of(n) * flushes / of(N::TimedLight).max(1.0) / frames / per_ms;
    let full = of(N::FullCycles) * of(N::Full) / of(N::TimedFull).max(1.0) / frames / per_ms;
    let bits = |from: usize, flushes: f64| {
        let ups = (0..64).filter(|&bit| counts[NAMED + from + bit] != 0);
        let ups: Vec<String> =
            ups.map(|bit| format!("{bit}:{:.0}", 100.0 * counts[NAMED + from + bit] as f64 / flushes.max(1.0))).collect();
        ups.join(" ")
    };
    let raised = |from: usize| (0..64).map(|bit| counts[NAMED + from + bit]).sum::<u64>() as f64;
    let (whole, fills) = (light(N::LightCycles), light(N::FillCycles));
    let down = counts[N::ToldDown as usize];
    format!(
        "native count ({SWITCH}): told_down={down} ({}); of {} tables left as they were whose fill was seen, otherwise={} \
         other_layout={}. Per frame over {frames:.0} frames: {:.0} light flushes and {:.0} more in {:.0} full ones; {:.1} bits \
         up at a light one, {:.1} at a full one; tables sent {:.0} with the bit up, {:.0} as the first of a list, {:.0} again \
         for a new root signature, {:.0} left alone; {:.0} root arguments; {:.0} tables filled there, {:.0} for dispatches. \
         Processor time per frame, all threads: light flush {whole:.2} ms, of it {fills:.2} in fills, so a step could save \
         {:.2} ms here at the most; full flush without it {full:.2} ms; {} samples cut. Bits up in 100 light flushes: {}; in \
         100 full ones: {}",
        if down == 0 { "the bits say all that changes" } else { "NOT 0: the bits cannot be trusted" },
        counts[N::Known as usize],
        counts[N::Otherwise as usize],
        counts[N::OtherLayout as usize],
        of(N::Light) / frames,
        of(N::Nested) / frames,
        of(N::Full) / frames,
        raised(0) / of(N::Light).max(1.0),
        raised(64) / of(N::Full).max(1.0),
        looked(N::Raised),
        looked(N::First),
        looked(N::Again),
        looked(N::Alone),
        looked(N::Roots),
        of(N::Fills) / frames,
        of(N::FillsElsewhere) / frames,
        whole - fills,
        counts[N::Cut as usize],
        bits(0, of(N::Light)),
        bits(64, of(N::Full)),
    )
}

/// The function at `ORIGINALS[which]`.
fn original(which: usize) -> extern "system" fn(usize, u64) -> u64 {
    // SAFETY: a detour's copy of the flush, stored before its hook can be reached; two integer arguments, no result
    // (`rax` is passed back as it comes).
    unsafe { std::mem::transmute(ORIGINALS[which].load(Acquire)) }
}

extern "system" fn light_flush(context: usize, bits: u64) -> u64 {
    let run = || original(0)(context, bits);
    let Some(views) = BOUND.get() else { return run() };
    MINE.with(|mine| {
        // SAFETY: the flush's own arguments, on its thread.
        let result = unsafe { mine.light(views, cmac_hle::frames_begun(), context, bits, run) };
        if !mine.in_full.get() {
            mine.over();
        }
        result
    })
}

extern "system" fn full_flush(context: usize, bits: u64) -> u64 {
    MINE.with(|mine| {
        let result = mine.full(bits, || original(1)(context, bits));
        mine.over();
        result
    })
}

/// Whether the count is asked for.
pub(crate) fn wanted() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| cmac_core::switch::on(SWITCH))
}

/// A fill of a graphics context's table, counted (with [`wanted`] only).
pub(crate) fn fill(run: impl FnOnce() -> u64) -> u64 {
    MINE.with(|mine| mine.fill(run))
}

/// Puts the two hooks in the image of `size` bytes at `base` if the count is asked for and both flushes begin as build
/// 1.0.2.1's do; says in one line what was done.
///
/// # Safety
/// `base` is where the title's image of `size` bytes is mapped and `blake3_hex` the hash of its file; no title thread runs
/// yet.
pub(crate) unsafe fn install(blake3_hex: &str, base: usize, size: usize) {
    if !wanted() {
        return;
    }
    // SAFETY: forwarded.
    match unsafe { place(blake3_hex, base, size) } {
        Ok(()) => tracing::info!("native count ({SWITCH}): the title's light and full flush are counted, a line about once a minute"),
        Err(why) => tracing::warn!("native count ({SWITCH}): nothing is counted: {why}"),
    }
}

/// # Safety
/// As [`install`].
unsafe fn place(blake3_hex: &str, base: usize, size: usize) -> Result<(), String> {
    if !blake3_hex.eq_ignore_ascii_case(crate::title_opt::TITLE_IMAGE_BLAKE3) {
        return Err("not build 1.0.2.1".into());
    }
    let tables = cmac_game::hooks::hooks(blake3_hex).and_then(|h| h.descriptor_tables).ok_or("no descriptor tables known")?;
    for (rva, entry) in [LIGHT, FULL] {
        let inside = rva + entry.len() <= size;
        // SAFETY: inside the mapped image, asked just before.
        if !inside || unsafe { std::slice::from_raw_parts((base + rva) as *const u8, entry.len()) } != entry {
            return Err(format!("the code at title+{rva:#x} is not build 1.0.2.1's"));
        }
    }
    let _ = BOUND.set(tables.bound[0]);
    let hooks = [(FULL, full_flush as *const () as usize, 1), (LIGHT, light_flush as *const () as usize, 0)];
    for ((rva, entry), hook, which) in hooks {
        // SAFETY: the start of a function of this exact image, compared above; whole pushes are displaced, which nothing
        // jumps into; the hook has its signature; no title thread runs yet.
        unsafe { cmac_loader::detour(base + rva, &entry[..DISPLACED], &[], hook, &ORIGINALS[which]) }
            .map_err(|e| format!("title+{rva:#x}: {e}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIEWS_AT: BoundViews = BoundViews {
        block: 0x1_2780,
        shader: 0x40,
        unordered: 0x39C0,
        constant: 0x5540,
        shader_loose: 0x9000,
        constant_loose: 0xA000,
        view_record: 0x18,
        constant_record: 0x38,
        bring: [0; 2],
    };

    /// A context, a pipeline and its layouts, as far as the count reads them.
    struct Title {
        context: Vec<u64>,
        pipeline: Vec<u64>,
        layouts: [Vec<u32>; 4],
    }

    impl Title {
        fn new() -> Self {
            // Each layout: one shader view, one unordered one, one constant; its slots are 10 * table and up.
            let layout = |i: u32| vec![0, 0, 3 | 1 << 24, 1 << 8 | 1 << 24, 0, 0, 10 * i, 10 * i + 1, 10 * i + 2];
            let mut title = Self { context: vec![0; 0x4_8000 / 8], pipeline: vec![0; 0x20], layouts: [0, 1, 2, 3].map(layout) };
            for i in 0..4 {
                title.pipeline[LAYOUTS / 8 + i] = title.layouts[i].as_ptr() as u64;
            }
            // Three tables; the fourth has no root index. Root constants: none, root views: two.
            title.pipeline[ROOTS / 8] = u64::from_le_bytes([0, 1, 2, 0xFF, 0, 0, 0, 0]);
            title.pipeline[VIEWS / 8] = u64::from_le_bytes([0, 2, 0, 0, 0, 0, 0, 0]);
            title.context[PIPELINE / 8] = title.pipeline.as_ptr() as u64;
            title
        }
        fn at(&self) -> usize {
            self.context.as_ptr() as usize
        }
    }

    fn all(mine: &Mine, names: [N; 8]) -> [u64; 8] {
        names.map(|n| mine.get(n))
    }

    /// One flush looked at: `fills` are the tables the title fills in it, by their new handles.
    fn look(mine: &Mine, title: &mut Title, frame: u64, bits: u64, fills: &[(usize, u64)]) {
        let context = title.context.as_mut_ptr();
        let run = || {
            for &(i, handle) in fills {
                // SAFETY: the test's own context, through the pointer it was read by.
                unsafe { context.add(LAST / 8 + i).write(handle) };
            }
            7
        };
        // SAFETY: the test's context and pipeline.
        assert_eq!(unsafe { mine.look(&VIEWS_AT, frame, context as usize, bits, run) }, 7);
    }

    #[test]
    fn a_table_is_counted_by_the_titles_rule_and_a_change_without_a_bit_is_seen() {
        let (mine, mut title) = (Mine::new(), Title::new());
        const OF: [N; 8] = [N::Raised, N::First, N::Again, N::Alone, N::ToldDown, N::Known, N::Otherwise, N::OtherLayout];
        // The list begins: table 0's bit is up (its fourth), the two others are the first of their list.
        look(&mine, &mut title, 5, 1 << 12, &[(0, 0x100), (1, 0x200), (2, 0x300)]);
        assert_eq!(all(&mine, OF), [1, 2, 0, 0, 0, 0, 0, 0]);
        // Nothing raised, then a new root signature: the same handles, whose fills were seen.
        look(&mine, &mut title, 5, 0, &[]);
        assert_eq!(all(&mine, OF), [1, 2, 0, 3, 0, 3, 0, 0]);
        look(&mine, &mut title, 5, ROOT_SIGNATURE | ROOT_VIEWS | ROOT_CONSTANTS, &[]);
        assert_eq!(all(&mine, OF), [1, 2, 3, 3, 0, 6, 0, 0]);
        assert_eq!(mine.get(N::Roots), 2, "two root views, and no constants in this pipeline");
        // A slot of table 1 changed and no bit up; then the same with its bit up and the table filled.
        title.context[(0x40 + 10 * 8) / 8] = 0xBEEF;
        look(&mine, &mut title, 5, 0, &[]);
        assert_eq!(all(&mine, OF), [1, 2, 3, 6, 0, 9, 1, 0]);
        look(&mine, &mut title, 5, 1 << 1, &[(1, 0x240)]);
        look(&mine, &mut title, 5, 0, &[]);
        assert_eq!(all(&mine, OF), [2, 2, 3, 11, 0, 14, 1, 0]);
        // Loose bytes in the constant slot of table 2 are a change too.
        // SAFETY: a slot's count in the test's context.
        unsafe { ((title.context.as_mut_ptr() as usize + 0xA000 + 22 * 2) as *mut u16).write(48) };
        look(&mine, &mut title, 5, 0, &[]);
        assert_eq!(mine.get(N::Otherwise), 2);
        // A handle that changes with the bit down is what must never be.
        look(&mine, &mut title, 5, 0, &[(0, 0x999)]);
        assert_eq!(mine.get(N::ToldDown), 1);
        // Another frame's handles are not taken for this one's; nor is a layout of another pipeline.
        let known = mine.get(N::Known);
        look(&mine, &mut title, 6, 0, &[]);
        assert_eq!(mine.get(N::Known), known);
        look(&mine, &mut title, 6, 1 << 1, &[(1, 0x280)]);
        title.pipeline[LAYOUTS / 8 + 1] = title.layouts[3].as_ptr() as u64;
        look(&mine, &mut title, 6, 0, &[]);
        assert_eq!((mine.get(N::Known), mine.get(N::OtherLayout)), (known + 1, 1));
    }

    #[test]
    fn a_table_of_no_entries_or_made_beforehand_is_told_from_a_filled_one() {
        let mut title = Title::new();
        // SAFETY: the test's context and pipeline.
        let sent = |title: &Title, bits, i| unsafe { sent(title.at(), bits, i) };
        assert_eq!(sent(&title, 1, 0), Sent::Changed { raised: true, fill: true });
        assert_eq!(sent(&title, 1, 1), Sent::Changed { raised: false, fill: true });
        assert_eq!(sent(&title, !0, 3), Sent::None);
        title.context[KEPT / 8] = 0x5000;
        assert_eq!(sent(&title, 1 << 4, 0), Sent::Changed { raised: true, fill: false });
        title.layouts[1][2] &= !0xFFFF;
        assert_eq!(sent(&title, 1 << 1, 1), Sent::None);
        title.context[LAST / 8 + 2] = 0x300;
        assert_eq!(sent(&title, 0xB, 2), Sent::Same { again: false });
        assert_eq!(sent(&title, ROOT_SIGNATURE, 2), Sent::Same { again: true });
    }

    #[test]
    fn a_light_flush_in_a_full_one_is_counted_there_and_its_time_taken_off() {
        let (mine, title) = (Mine::new(), Title::new());
        let context = title.at();
        // SAFETY: the test's context.
        let light = |bits| unsafe { mine.light(&VIEWS_AT, 1, context, bits, || mine.fill(|| 3)) };
        for _ in 0..200 {
            assert_eq!(mine.full(1 << 24 | 1 << 36, || light(1 << 36)), 3);
            assert_eq!(light(1 << 36), 3);
        }
        mine.fill(|| 0);
        let [light, nested, full, fills, elsewhere] =
            [N::Light, N::Nested, N::Full, N::Fills, N::FillsElsewhere].map(|n| mine.get(n));
        assert_eq!((light, nested, full, fills, elsewhere), (200, 200, 200, 400, 1));
        // Every flush is either timed (or cut) or looked at, and neither gets nearly all.
        let timed = mine.get(N::TimedLight) + mine.get(N::Cut);
        assert_eq!(timed + mine.get(N::Looked), 400);
        assert!((100..300).contains(&timed), "{timed} of 400 timed");
        assert!(mine.get(N::FillCycles) <= mine.get(N::LightCycles) && mine.get(N::NestedCycles) <= mine.get(N::LightCycles));
        // The bits of a light flush in a full one are not counted twice.
        assert_eq!([24, 36, 64 + 24, 64 + 36].map(|bit| mine.counts[NAMED + bit].get()), [0, 200, 200, 200]);
    }

    #[test]
    fn the_line_scales_what_was_looked_at_and_timed_to_all_flushes() {
        let mut counts = [0; COUNTS];
        for (n, count) in [
            (N::Light, 6000),
            (N::Nested, 2000),
            (N::Full, 2000),
            (N::Looked, 4000),
            (N::Raised, 8000),
            (N::TimedLight, 4000),
            (N::LightCycles, 4_000_000),
            (N::FillCycles, 1_000_000),
        ] {
            counts[n as usize] = count;
        }
        counts[NAMED + 36] = 3000;
        // Two frames at 1,000,000 cycles a millisecond: 8000 flushes of 1000 cycles are 8 ms, 4 a frame.
        let said = line(&counts, 2.0, 1_000_000.0);
        for part in [
            "told_down=0 (the bits say all that changes)",
            "3000 light flushes and 1000 more in 1000 full ones",
            "tables sent 8000 with the bit up",
            "light flush 4.00 ms, of it 1.00 in fills, so a step could save 3.00 ms",
            "in 100 light flushes: 36:50;",
        ] {
            assert!(said.contains(part), "{part:?} is not in {said:?}");
        }
        counts[N::ToldDown as usize] = 2;
        assert!(line(&counts, 2.0, 1.0).contains("told_down=2 (NOT 0"));
    }

    #[test]
    fn whole_pushes_are_displaced() {
        use iced_x86::{Code, Decoder, DecoderOptions};
        for (rva, entry) in [LIGHT, FULL] {
            let mut decoder = Decoder::with_ip(64, entry, 0x1_4000_0000 + rva as u64, DecoderOptions::NONE);
            let mut at = 0;
            while at < DISPLACED {
                let push = decoder.decode();
                assert_eq!(push.code(), Code::Push_r64);
                at += push.len();
            }
            assert_eq!(at, DISPLACED);
        }
    }

    #[test]
    fn another_build_or_other_code_is_left_alone() {
        let known = crate::title_opt::TITLE_IMAGE_BLAKE3;
        let mut image = vec![0_u8; FULL.0 + 0x40];
        for (rva, entry) in [LIGHT, FULL] {
            image[rva..rva + entry.len()].copy_from_slice(entry);
        }
        // SAFETY: the test's image, in which nothing may be written, which is what is tested.
        let mut refused = |hash: &str, at: Option<usize>, size: usize| {
            let was = image.clone();
            if let Some(at) = at {
                image[at] ^= 1;
            }
            let before = image.clone();
            let error = unsafe { place(hash, image.as_ptr() as usize, size) }.unwrap_err();
            assert_eq!(image, before, "written to");
            image = was;
            error
        };
        assert!(refused("00", None, FULL.0 + 0x40).contains("not build"));
        assert!(refused(known, Some(LIGHT.0 + LIGHT.1.len() - 1), FULL.0 + 0x40).contains("title+0x32130"));
        assert!(refused(known, Some(FULL.0 + 15), FULL.0 + 0x40).contains("title+0x32520"));
        assert!(refused(known, None, FULL.0 + 8).contains("title+0x32520"));
    }
}
