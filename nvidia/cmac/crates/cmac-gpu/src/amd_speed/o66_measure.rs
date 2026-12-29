//! o66-measure (order 66 REPORT.md section C, "one shared AMD-gated measurement build",
//! 2026-12-28): measurement only, behind one switch, `CMAC_AMD_O66_MEASURE` (off by default; on
//! only on an AMD card, vendor 0x1002, [`super::Switch`]). Off, and on every other card, no hook
//! here does any work: no line, no event, no count, no mark, so the recorded commands and the log
//! are as they were. On, nothing a frame records changes either, except the one timer mark of
//! the green speck scrub (no command; a timestamp only while `CMAC_CARD_TIMES` measures).
//!
//! The items (their order 66 names):
//! - **T02-P3, own-pass compiles** ([`compiled`]): every `crate::host::compile` (fxc at run time)
//!   timed: entry, profile, ms, thread, before or in the world. A line each, the black box's
//!   `amd.o66_compile` (934), and the totals on the minute line.
//! - **T06-P2, texture rows** ([`texture_rows`]): the `CMAC_CARD_TIMES` window's texture-area
//!   layer rows (uploads into texture objects, mip handles' copies, texture uploads) and the
//!   scrub's, always printed (0 when absent), beside the costs line, which lists only its
//!   heaviest forty; `amd.o66_measure` (937) aux 6.
//! - **T08-P1 narrowed, RT line** ([`second`] every 5 s): the title's build, rehydrate and copy
//!   calls a frame, the structures rehydrated and those over a standing one, updates made full
//!   builds and resized: `crate::rt`'s counters at info, read without resetting them (no content
//!   hash, no merge census, no new marks). `amd.o66_rt` (935).
//! - **T13-P4, cascade phases** ([`cascade_phase`]): render phases 21 to 26 also get
//!   `crate::cardzones`' line by program (`CMAC_CARD_TIMES`), however light; the black box keeps
//!   their rows as for any detailed phase (`phase_program`, 890).
//! - **T14-P4, world-frame split**: in the black box crate (`detect::card_rest`), read there when
//!   this switch's meta `speed.CMAC_AMD_O66_MEASURE` is on.
//! - **T14-P7, scrub mark** ([`SCRUB_MARK`], [`scrubbed`]): the green speck scrub gets a card timer
//!   mark of its own, so its time leaves the title row before it.
//! - **T10-P2, pacer dry during a hold** ([`pacer_hold`], [`pacer_released`]): each pacer hold
//!   classed by the graphics backlog at its start and at its release: already dry, went dry during
//!   it, never dry, with the held µs of each (an upper bound of the dry time: the instant the
//!   queue went dry is not taken). `amd.o66_pacer` (936), every 5 s.
//! - **Memory lines L1-L8** (follow-up 5): L1 the commit split once a minute ([`second`]); L2 the
//!   budget change at INFO with the reservations ([`budget_changed`]); L3 the account's line with
//!   the card's classes at INFO (`crate::hostmem`, [`account_line_info`]); L4 is `crate::pieces`'
//!   minute line and L6's texture heaps `crate::mips::heaps_minute`, both already at INFO; L5 the
//!   ray-tracing memory on the minute line; L6's placed-buffer heaps on L1; L8 unchanged.
//!   `amd.o66_measure` aux 1 and 2.
//! - **LeakPlug address line** (follow-up 3, [`unbuilt_drop`]): once a program, at the
//!   "top level not built yet" drop, the title's address and what the structure map holds there.
//!   `amd.o66_measure` aux 3.
//! - **T11-P2 step 1, forced-sibling count** ([`forced_stock_pso`]): the distinct stock pipelines
//!   each planned compute program published before the fence; a forced program with more than
//!   one is the case T11-P2's fix is for. On the minute line; `amd.o66_measure` aux 4.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use mudskipper_blackbox::payload::pack_u32x2;

/// The switch.
pub const SWITCH: &str = "CMAC_AMD_O66_MEASURE";

static ON: super::Switch = super::Switch::new(SWITCH);

/// Whether the measurement is on: [`SWITCH`] set to an on word and an AMD card.
#[inline]
pub fn on() -> bool {
    ON.on()
}

/// `amd.o66_compile`: one own-pass compile. `aux` bit 0 in the world, bit 1 compiled; `text` the
/// entry; `p` = `[µs, frame, compiles so far, µs of all so far]`.
pub const EV_COMPILE: u16 = 934;
/// `amd.o66_rt`: every 5 s, the title's ray-tracing calls (×10 a frame). `p` =
/// `[pack(build calls, rehydrate calls), pack(rehydrated, over a standing one), pack(updates made
/// full builds, updates resized), pack(copy calls, frames)]`.
pub const EV_RT: u16 = 935;
/// `amd.o66_pacer`: every 5 s with a hold, the pacer's holds by the backlog. `p` =
/// `[pack(holds, went dry during it), pack(dry at its start, never dry), µs held of those that
/// went dry, µs held of those dry at the start]`.
pub const EV_PACER: u16 = 936;
/// `amd.o66_measure`: the other items, by `aux`: 1 the minute's commit split (`[commit, working
/// set, the layer's in the PC, the rest]` bytes); 2 a budget change (`[budget before, budget
/// now, pack(local available MB, local reserved MB), pack(non-local budget MB, changes)]`); 3 a
/// program's first not-built drop (`[program, title address, what is there (0 nothing, 1 a top
/// level, 2 a bottom level, 3 inside a structure, 4 no address), its size]`); 4 the forced
/// siblings' census (`[planned programs, forced, forced with more than one stock pipeline, most
/// pipelines of one]`); 6 the texture rows (`[µs a frame: uploads into texture objects, mip
/// handles' copies, texture uploads, the scrub]`).
pub const EV_MEASURE: u16 = 937;

/// The scrub's timer mark (`crate::light::scrub_after`).
pub const SCRUB_MARK: &str = "layer: green speck scrub";

/// The texture-area layer rows T06-P2 prints always, and the scrub's, by the start of their name
/// (a family's sub-rows, "...: copies", count in its family).
pub const TEXTURE_ROWS: [&str; 4] =
    ["layer: uploads into texture objects", "layer: mip handles' copies", "layer: texture uploads", SCRUB_MARK];

/// The cascade's render phases (T13-P4).
pub const CASCADE_PHASES: std::ops::RangeInclusive<u32> = 21..=26;

/// Seconds between the RT and pacer lines.
const WINDOW_S: f64 = 5.0;
/// Seconds between the minute lines.
const MINUTE_S: f64 = 60.0;

fn bb() -> bool {
    mudskipper_blackbox::running()
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The run's start for this module's clocks.
fn start() -> Instant {
    static START: OnceLock<Instant> = OnceLock::new();
    *START.get_or_init(Instant::now)
}

// ---------------------------------------------------------------------------------------------
// T02-P3: own-pass compiles

static COMPILES: AtomicU64 = AtomicU64::new(0);
static COMPILE_US: AtomicU64 = AtomicU64::new(0);
static COMPILES_IN_WORLD: AtomicU64 = AtomicU64::new(0);
static COMPILE_US_IN_WORLD: AtomicU64 = AtomicU64::new(0);

/// `crate::host::compile` while [`on`]: `entry` of `profile` compiled (`ok`) or not in `took`.
pub fn compiled(entry: &str, profile: &str, took: Duration, ok: bool) {
    if !on() {
        return;
    }
    let us = took.as_micros() as u64;
    let world = crate::sessionwatch::clock().in_world();
    let n = COMPILES.fetch_add(1, Relaxed) + 1;
    let all = COMPILE_US.fetch_add(us, Relaxed) + us;
    if world {
        COMPILES_IN_WORLD.fetch_add(1, Relaxed);
        COMPILE_US_IN_WORLD.fetch_add(us, Relaxed);
    }
    let thread = std::thread::current();
    let thread = thread.name().unwrap_or("(unnamed)");
    let frame = crate::frame::current();
    tracing::info!(
        "o66 measure (CMAC_AMD_O66_MEASURE): own-pass compile {entry} ({profile}) {:.2} ms on thread {thread}, {}, frame \
         {frame}{}; {n} compiles so far, {:.1} ms in all",
        us as f64 / 1e3,
        if world { "in the world" } else { "before the world" },
        if ok { "" } else { ", did not compile" },
        all as f64 / 1e3,
    );
    if bb() {
        let aux = u16::from(world) | u16::from(ok) << 1;
        super::event_text(EV_COMPILE, aux, entry, [us, frame, n, all]);
    }
}

// ---------------------------------------------------------------------------------------------
// T06-P2 / T14-P7: the texture rows and the scrub

static SCRUBS: AtomicU64 = AtomicU64::new(0);

/// `crate::light::scrub_after` put the scrub in (while [`on`], after its mark).
pub fn scrubbed() {
    SCRUBS.fetch_add(1, Relaxed);
}

/// The rows of `all` (`crate::cardzones::report`'s: ms a frame, stretches a frame, the longest ms,
/// name) of each of [`TEXTURE_ROWS`]' families: the family's ms and stretches a frame summed, and
/// its rows' text. Pure.
pub fn texture_families(all: &[(f64, f64, f64, String)]) -> [(f64, f64, Vec<String>); 4] {
    let mut out: [(f64, f64, Vec<String>); 4] = Default::default();
    for (ms, n, longest, name) in all {
        // (The longest family name first: none is the start of another today, but stay exact.)
        let Some(i) = TEXTURE_ROWS.iter().position(|f| name == f || name.starts_with(&format!("{f}:")) || name.starts_with(&format!("{f} ("))) else {
            continue;
        };
        out[i].0 += ms;
        out[i].1 += n;
        out[i].2.push(format!("{name} {ms:.4} ({n:.2}, {longest:.3})"));
    }
    out
}

/// `crate::cardzones::report`, after its rows are made and sorted: the texture rows' line, while
/// [`on`].
pub fn texture_rows(frames: f64, all: &[(f64, f64, f64, String)]) {
    if !on() {
        return;
    }
    let fam = texture_families(all);
    let said: Vec<String> = TEXTURE_ROWS
        .iter()
        .zip(&fam)
        .map(|(name, (ms, n, rows))| {
            let rows = if rows.len() > 1 { format!(" [{}]", rows.join("; ")) } else { String::new() };
            format!("{name} {ms:.4} ({n:.2}){rows}")
        })
        .collect();
    tracing::info!(
        "o66 measure (CMAC_AMD_O66_MEASURE): the texture-area rows of the card's time (CMAC_CARD_TIMES), always, ms a \
         frame (stretches a frame) over {frames:.0} frames: {}; scrubs put in {:.2} a frame",
        said.join("; "),
        SCRUBS.swap(0, Relaxed) as f64 / frames.max(1.0),
    );
    if bb() {
        let us = |i: usize| (fam[i].0 * 1e3).round() as u64;
        super::event(EV_MEASURE, 6, [us(0), us(1), us(2), us(3)]);
    }
}

// ---------------------------------------------------------------------------------------------
// T13-P4: the cascade phases

/// Whether render phase `n` is a cascade phase given a line while `on`. Pure.
pub fn cascade_phase_for(on: bool, n: u32) -> bool {
    on && CASCADE_PHASES.contains(&n)
}

/// `crate::cardzones`' `area_phase`: render phases 21 to 26 also get a line by program while
/// [`on`].
pub fn cascade_phase(n: u32) -> bool {
    if !CASCADE_PHASES.contains(&n) {
        return false;
    }
    let more = cascade_phase_for(on(), n);
    static SAID: AtomicBool = AtomicBool::new(false);
    if more && !SAID.swap(true, Relaxed) {
        tracing::info!(
            "o66 measure (CMAC_AMD_O66_MEASURE): render phases 21 to 26 (the cascade) also get a line by program \
             (CMAC_CARD_TIMES), however light"
        );
    }
    more
}

// ---------------------------------------------------------------------------------------------
// T10-P2: the pacer's holds by the backlog

/// The hold's start (µs since [`start`] + 1; 0 none) and whether the card was dry then.
static HOLD_AT: AtomicU64 = AtomicU64::new(0);
static HOLD_DRY: AtomicBool = AtomicBool::new(false);
/// holds, went dry, dry at the start, never dry, µs went dry, µs dry at the start, µs never.
static HOLDS: [AtomicU64; 7] = [const { AtomicU64::new(0) }; 7];

fn dry_now() -> bool {
    super::submission::syncs::dry(crate::host::copylane::graphics_backlog())
}

/// The pacer holds a flip (`frame::framepace::Pacer::arrived`), while [`on`].
pub fn pacer_hold() {
    if !on() {
        return;
    }
    HOLD_DRY.store(dry_now(), Relaxed);
    HOLD_AT.store(start().elapsed().as_micros() as u64 + 1, Relaxed);
}

/// The class of a hold by whether the card was dry at its start and at its release: 1 went dry
/// during it, 2 dry at its start, 3 never dry. Pure.
pub const fn hold_class(dry_at_start: bool, dry_at_release: bool) -> usize {
    match (dry_at_start, dry_at_release) {
        (true, _) => 2,
        (false, true) => 1,
        (false, false) => 3,
    }
}

/// The pacer released a flip (`frame::framepace::Pacer::released`); `held` whether it was held.
pub fn pacer_released(held: bool) {
    if !on() {
        return;
    }
    let at = HOLD_AT.swap(0, Relaxed);
    if !held || at == 0 {
        return;
    }
    let us = (start().elapsed().as_micros() as u64 + 1).saturating_sub(at);
    let class = hold_class(HOLD_DRY.load(Relaxed), dry_now());
    HOLDS[0].fetch_add(1, Relaxed);
    HOLDS[class].fetch_add(1, Relaxed);
    HOLDS[class + 3].fetch_add(us, Relaxed);
}

fn pacer_window(frames: f64) {
    let h: [u64; 7] = std::array::from_fn(|i| HOLDS[i].swap(0, Relaxed));
    if h[0] == 0 {
        return;
    }
    let ms = |us: u64| us as f64 / 1e3 / frames;
    tracing::info!(
        "o66 measure (CMAC_AMD_O66_MEASURE): the pacer's holds over {frames:.0} frames: {} ({:.2} a frame); the card went \
         dry during {} of them ({:.3} ms a frame held, a bound of the dry time), was dry at the start of {} ({:.3} ms \
         held), never dry in {} ({:.3} ms held)",
        h[0],
        h[0] as f64 / frames,
        h[1],
        ms(h[4]),
        h[2],
        ms(h[5]),
        h[3],
        ms(h[6]),
    );
    if bb() {
        super::event(EV_PACER, 0, [pack_u32x2(h[0], h[1]), pack_u32x2(h[2], h[3]), h[4], h[5]]);
    }
}

// ---------------------------------------------------------------------------------------------
// T08-P1 narrowed: the RT line

/// `crate::rt::o66_counts`' order.
pub const RT_COUNTS: [&str; 8] = [
    "title build calls",
    "title rehydrate calls",
    "title copy calls",
    "structures built",
    "structures rehydrated",
    "rehydrates over a standing structure",
    "updates made full builds (no structure)",
    "updates resized",
];

static RT_LAST: Mutex<Option<[u64; 8]>> = Mutex::new(None);

/// What came since `last` of `now` (a count reset under it, by a diagnostics report, gives its
/// value since). Pure.
pub fn since(last: [u64; 8], now: [u64; 8]) -> [u64; 8] {
    std::array::from_fn(|i| if now[i] >= last[i] { now[i] - last[i] } else { now[i] })
}

fn rt_window(frames: f64) {
    let now = crate::rt::o66_counts();
    let d = {
        let mut last = lock(&RT_LAST);
        let d = last.map_or(now, |l| since(l, now));
        *last = Some(now);
        d
    };
    if d.iter().all(|&n| n == 0) {
        return;
    }
    let per = |i: usize| d[i] as f64 / frames;
    let said: Vec<String> = RT_COUNTS.iter().enumerate().map(|(i, n)| format!("{n} {:.2}", per(i))).collect();
    tracing::info!(
        "o66 measure (CMAC_AMD_O66_MEASURE): ray tracing a frame over {frames:.0} frames: {}",
        said.join(", ")
    );
    if bb() {
        let x10 = |i: usize| (per(i) * 10.0).round() as u64;
        super::event(
            EV_RT,
            0,
            [pack_u32x2(x10(0), x10(1)), pack_u32x2(x10(4), x10(5)), pack_u32x2(x10(6), x10(7)), pack_u32x2(x10(2), frames as u64)],
        );
    }
}

// ---------------------------------------------------------------------------------------------
// Follow-up 3: the not-built drop's address

/// What [`crate::rt`]'s structure map holds at a dropped program's title address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeldAt {
    /// The view gave no address.
    NoAddress,
    Nothing,
    /// A structure at that address: a top level or not, its size.
    Structure { top: bool, size: u64 },
    /// Inside a structure that starts `below` bytes before it.
    Inside { top: bool, below: u64, size: u64 },
}

impl HeldAt {
    fn code(self) -> u64 {
        match self {
            HeldAt::Nothing => 0,
            HeldAt::Structure { top: true, .. } => 1,
            HeldAt::Structure { top: false, .. } => 2,
            HeldAt::Inside { .. } => 3,
            HeldAt::NoAddress => 4,
        }
    }

    fn size(self) -> u64 {
        match self {
            HeldAt::Structure { size, .. } | HeldAt::Inside { size, .. } => size,
            _ => 0,
        }
    }

    fn said(self) -> String {
        match self {
            HeldAt::NoAddress => "the view gave no address".into(),
            HeldAt::Nothing => "no structure at or around it".into(),
            HeldAt::Structure { top, size } => {
                format!("a {} of {size} bytes", if top { "top level (not the one bound?)" } else { "bottom level, not a top level" })
            }
            HeldAt::Inside { top, below, size } => format!(
                "inside a {} of {size} bytes that starts {below} bytes before it",
                if top { "top level" } else { "bottom level" }
            ),
        }
    }
}

static UNBUILT_SAID: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// `crate::rt::structure`'s not-built drop of program `hash` with the title's address `title`,
/// while [`on`]: once a program, the address and what the map holds there (`held`).
pub fn unbuilt_drop(hash: &str, title: Option<u64>, held: impl FnOnce() -> HeldAt) {
    if !on() {
        return;
    }
    {
        let mut said = lock(&UNBUILT_SAID);
        if said.iter().any(|h| h == hash) || said.len() >= 64 {
            return;
        }
        said.push(hash.to_owned());
    }
    let held = held();
    tracing::info!(
        "o66 measure (CMAC_AMD_O66_MEASURE): ray tracing, program {hash}'s top level is not built: the title's address \
         {}, the structure map holds {} (frame {})",
        title.map_or("none".to_owned(), |t| format!("{t:#x}")),
        held.said(),
        crate::frame::current(),
    );
    if bb() {
        let program = u64::from_str_radix(hash, 16).unwrap_or(0);
        super::event(EV_MEASURE, 3, [program, title.unwrap_or(0), held.code(), held.size()]);
    }
}

// ---------------------------------------------------------------------------------------------
// T11-P2 step 1: the forced programs' stock pipelines

/// Planned compute programs, at most this many kept.
const MOST_PROGRAMS: usize = 64;
/// Distinct stock pipelines kept a program.
const MOST_PSOS: usize = 8;

/// (program, forced, its distinct stock pipelines, more seen than kept).
static STOCK: Mutex<Vec<(u64, bool, Vec<usize>, bool)>> = Mutex::new(Vec::new());

/// Adds pipeline `pso` to `program`'s distinct ones in `table`. Pure but for `table`.
pub fn note_pso(table: &mut Vec<(u64, bool, Vec<usize>, bool)>, program: u64, forced: bool, pso: usize) {
    let i = match table.iter().position(|e| e.0 == program) {
        Some(i) => i,
        None if table.len() < MOST_PROGRAMS => {
            table.push((program, forced, Vec::new(), false));
            table.len() - 1
        }
        None => return,
    };
    let e = &mut table[i];
    e.1 |= forced;
    if !e.2.contains(&pso) {
        if e.2.len() < MOST_PSOS { e.2.push(pso) } else { e.3 = true }
    }
}

/// `crate::tune::siblings::made`: a compute pipeline `pso` of planned program `program`
/// (`forced`: one of `tune::forced`'s) published before the fence, while [`on`].
pub fn forced_stock_pso(program: u64, forced: bool, pso: usize) {
    if !on() {
        return;
    }
    note_pso(&mut lock(&STOCK), program, forced, pso);
}

/// The census of [`STOCK`]: planned programs, forced, forced with more than one, most of one;
/// and the forced programs with more than one, as text. Pure.
pub fn census(table: &[(u64, bool, Vec<usize>, bool)]) -> ([u64; 4], Vec<String>) {
    let forced = table.iter().filter(|e| e.1).count() as u64;
    let many: Vec<String> = table
        .iter()
        .filter(|e| e.1 && e.2.len() > 1)
        .map(|e| format!("{:016x} x{}{}", e.0, e.2.len(), if e.3 { "+" } else { "" }))
        .collect();
    let most = table.iter().map(|e| e.2.len() as u64).max().unwrap_or(0);
    ([table.len() as u64, forced, many.len() as u64, most], many)
}

// ---------------------------------------------------------------------------------------------
// Memory: L2 the budget change, L3 the account's line, L1 / L5 / L6 the minute

static BUDGET_CHANGES: AtomicU64 = AtomicU64::new(0);

/// `crate::hostmem`'s account line: written at INFO (and as often as with debug on) while [`on`].
pub fn account_line_info() -> bool {
    on()
}

/// `Host::video_memory`'s budget change (256 MB or more): from `before` to `now` bytes, with the
/// local and non-local groups' `[budget, use, available for reservation, reserved]`, while [`on`].
pub fn budget_changed(before: u64, now: u64, local: [u64; 4], non_local: [u64; 4]) {
    if !on() {
        return;
    }
    let n = BUDGET_CHANGES.fetch_add(1, Relaxed) + 1;
    let mb = |b: u64| b >> 20;
    let secs = start().elapsed().as_secs_f64();
    tracing::info!(
        "o66 measure (CMAC_AMD_O66_MEASURE): the card's budget changed from {} MB to {} MB at minute {:.1} (frame {}), \
         change {n} of the run; the card's own: in use {} MB, available for reservation {} MB, reserved {} MB; the PC's \
         shared: budget {} MB, in use {} MB, available for reservation {} MB, reserved {} MB",
        mb(before),
        mb(now),
        secs / 60.0,
        crate::frame::current(),
        mb(local[1]),
        mb(local[2]),
        mb(local[3]),
        mb(non_local[0]),
        mb(non_local[1]),
        mb(non_local[2]),
        mb(non_local[3]),
    );
    if bb() {
        super::event(
            EV_MEASURE,
            2,
            [before, now, pack_u32x2(mb(local[2]), mb(local[3])), pack_u32x2(mb(non_local[0]), n)],
        );
    }
}

/// The process's working set and page faults (`PROCESS_MEMORY_COUNTERS`, one call, no walk).
fn working_set() -> (u64, u64) {
    use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut c = PROCESS_MEMORY_COUNTERS { cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32, ..Default::default() };
    // SAFETY: our own process and a sized structure.
    unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) };
    (c.WorkingSetSize as u64, u64::from(c.PageFaultCount))
}

static FAULTS_LAST: AtomicU64 = AtomicU64::new(0);

fn minute_lines() {
    use crate::hostmem::Place;
    let mb = |b: u64| b >> 20;
    let commit = crate::host::private_bytes();
    let (ws, faults) = working_set();
    let faults_minute = faults.saturating_sub(FAULTS_LAST.swap(faults, Relaxed));
    let a = crate::hostmem::now();
    let pc = a.total(Place::Pc);
    let card = a.total(Place::Card);
    let wc = crate::hostmem::title_wc_heap_use().map_or(0, |[_, size, _]| size);
    let rest = commit.saturating_sub(pc).saturating_sub(wc);
    let system = crate::host::system_commit().map_or("unknown".to_owned(), |(u, l)| format!("{} of {} MB", mb(u), mb(l)));
    let [placed, given_back, refused, heaps, released] = crate::heaps::counts();
    tracing::info!(
        "o66 measure (CMAC_AMD_O66_MEASURE) L1, the commit split, MB: process commit {} = the layer's in the PC {} + the \
         title's write-combined heap {} + the rest {} (the title's own, the allocator's, the copy slabs, unnamed); the \
         layer's on the card {}; working set {}; page faults this minute {faults_minute}; system commit {system}; \
         placed-buffer heaps held {heaps}, released {released} since the start (buffers placed {placed}, given back \
         {given_back}, refused {refused})",
        mb(commit),
        mb(pc),
        mb(wc),
        mb(rest),
        mb(card),
        mb(ws),
    );
    if bb() {
        super::event(EV_MEASURE, 1, [commit, ws, pc, rest]);
    }
    let [alive, bytes, tops, scratch, slab_bytes, slabs] = crate::rt::o66_memory();
    tracing::info!(
        "o66 measure (CMAC_AMD_O66_MEASURE) L5, ray tracing's memory: structures alive {alive} ({tops} top levels), {} MB; \
         the layer's scratch at most {} MB a call; prebuilt structures' buffers {slabs} ({} MB)",
        mb(bytes),
        mb(scratch),
        mb(slab_bytes),
    );
    let compiles = format!(
        "{} ({:.1} ms), of them in the world {} ({:.1} ms)",
        COMPILES.load(Relaxed),
        COMPILE_US.load(Relaxed) as f64 / 1e3,
        COMPILES_IN_WORLD.load(Relaxed),
        COMPILE_US_IN_WORLD.load(Relaxed) as f64 / 1e3
    );
    let (c, many) = census(&lock(&STOCK));
    tracing::info!(
        "o66 measure (CMAC_AMD_O66_MEASURE): own-pass compiles since the start {compiles}; budget changes {}; self-tuning \
         siblings' stock pipelines before the fence: planned compute programs {}, forced {}, forced with more than one \
         stock pipeline {} (the most of one program {}){}",
        BUDGET_CHANGES.load(Relaxed),
        c[0],
        c[1],
        c[2],
        c[3],
        if many.is_empty() { String::new() } else { format!(": {}", many.join(", ")) },
    );
    if bb() && c[0] > 0 {
        super::event(EV_MEASURE, 4, c);
        super::meta("o66.forced_many", &c[2].to_string());
    }
}

// ---------------------------------------------------------------------------------------------
// The clock

/// (seconds and frames since the last 5 s window, seconds since the last minute).
static CLOCK: Mutex<(f64, f64, f64)> = Mutex::new((0.0, 0.0, 0.0));

/// `crate::sessionwatch::second`, once a second: `secs` of it and `fps`. The 5 s lines (RT,
/// pacer) and the minute's (memory, compiles, siblings), while [`on`].
pub fn second(secs: f64, fps: f64) {
    if !on() {
        return;
    }
    let (window, minute, frames) = {
        let mut c = lock(&CLOCK);
        c.0 += secs;
        c.1 += fps * secs;
        c.2 += secs;
        let window = c.0 >= WINDOW_S;
        let frames = c.1.max(1.0);
        if window {
            (c.0, c.1) = (0.0, 0.0);
        }
        let minute = c.2 >= MINUTE_S;
        if minute {
            c.2 = 0.0;
        }
        (window, minute, frames)
    };
    if window {
        rt_window(frames);
        pacer_window(frames);
    }
    if minute {
        minute_lines();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_on_another_card_and_by_default() {
        super::super::test_card(false, || {
            assert!(!on());
            assert!(!cascade_phase(23));
        });
        assert!(!cascade_phase_for(false, 23));
    }

    #[test]
    fn cascade_phases_are_21_to_26() {
        for n in 21..=26 {
            assert!(cascade_phase_for(true, n));
        }
        for n in [1, 11, 15, 20, 27, 65] {
            assert!(!cascade_phase_for(true, n), "{n}");
        }
    }

    #[test]
    fn texture_rows_by_family() {
        let all = vec![
            (0.2, 3.0, 0.1, "layer: uploads into texture objects".to_owned()),
            (0.05, 1.0, 0.1, "layer: uploads into texture objects: copies".to_owned()),
            (0.01, 1.0, 0.01, "layer: texture uploads (compute queue)".to_owned()),
            (0.3, 1.0, 0.3, "phase 11".to_owned()),
            (0.012, 1.0, 0.012, SCRUB_MARK.to_owned()),
            (0.4, 1.0, 0.4, "layer: uploads into texture objectsX".to_owned()),
        ];
        let f = texture_families(&all);
        assert!((f[0].0 - 0.25).abs() < 1e-9, "{:?}", f[0]);
        assert_eq!(f[0].2.len(), 2);
        assert_eq!(f[1].2.len(), 0, "absent: 0");
        assert!((f[2].0 - 0.01).abs() < 1e-9);
        assert!((f[3].0 - 0.012).abs() < 1e-9);
    }

    #[test]
    fn holds_classed_by_the_backlog() {
        assert_eq!(hold_class(false, true), 1, "went dry during the hold");
        assert_eq!(hold_class(true, true), 2);
        assert_eq!(hold_class(true, false), 2);
        assert_eq!(hold_class(false, false), 3);
    }

    #[test]
    fn rt_counts_since_the_last_window() {
        let d = since([5, 0, 3, 0, 0, 0, 0, 9], [7, 1, 3, 0, 0, 0, 0, 2]);
        assert_eq!(d, [2, 1, 0, 0, 0, 0, 0, 2], "a count reset under it gives its value since");
    }

    #[test]
    fn forced_programs_with_two_stock_pipelines() {
        let mut t = Vec::new();
        note_pso(&mut t, 0xa53a, true, 1);
        note_pso(&mut t, 0xa53a, true, 1);
        note_pso(&mut t, 0xa53a, true, 2);
        note_pso(&mut t, 0x7188, true, 3);
        note_pso(&mut t, 0x1234, false, 4);
        note_pso(&mut t, 0x1234, false, 5);
        let (c, many) = census(&t);
        assert_eq!(c, [3, 2, 1, 2]);
        assert_eq!(many, vec!["000000000000a53a x2".to_owned()]);
        for pso in 10..30 {
            note_pso(&mut t, 0x7188, true, pso);
        }
        let (c, many) = census(&t);
        assert_eq!(c[3], MOST_PSOS as u64);
        assert!(many.iter().any(|m| m.ends_with('+')), "{many:?}");
    }

    #[test]
    fn held_at_codes() {
        assert_eq!(HeldAt::Nothing.code(), 0);
        assert_eq!(HeldAt::Structure { top: true, size: 1 }.code(), 1);
        assert_eq!(HeldAt::Structure { top: false, size: 1 }.code(), 2);
        assert_eq!(HeldAt::Inside { top: false, below: 4, size: 9 }.code(), 3);
        assert_eq!(HeldAt::NoAddress.code(), 4);
        assert_eq!(HeldAt::Inside { top: false, below: 4, size: 9 }.size(), 9);
    }
}
