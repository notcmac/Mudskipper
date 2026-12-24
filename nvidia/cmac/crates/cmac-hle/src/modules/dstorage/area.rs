//! The area map (the learning plan's A3, 2026-12-23): which streamed data the game asks for
//! while the camera is in each part of the map, learned across runs, so the loading ahead
//! (A4, [`super::prefetch`]) knows what a place needs before the camera gets there.
//!
//! - **Where:** `cmac_gpu::whereabouts`, published by the render thread once a frame. Cells are
//!   64 m squares on the ground plane, the `u32` the library's `use.bin` keeps.
//! - **Recording:** at enqueue only ([`requested`], the title's thread): a BCPack request from
//!   a file goes into a lock-free ring as (the store's short key, its bytes, the cell word). One
//!   relaxed load while off. (BCPack only: the loading ahead warms nothing else in v1, and the
//!   in-memory zlib cache already holds plain zlib.)
//! - **One thread, `cmac-library`** (review A A3-4): every 100 ms it samples the camera (visits,
//!   moves, dwell, speed and heading for A4), every 5 s it drains the ring into the map, then
//!   the loading ahead's tick ([`super::prefetch`]); every 180 s and at the run's end it saves
//!   `area.bin` ([`file`]) and records event 899.
//! - **The map:** per cell its keys (one count per visit), visits, dwell and the cells driven to
//!   next. A run that has 5 minutes of settled play ages it once (×0.9; small entries go). Caps:
//!   2,048 keys a cell (trimmed to 1,792), 16 next cells, 4 million keys, a 128 MiB file.
//! - **Runs:** this map's run is the `area_run` (counted after 5 settled minutes); the store's
//!   is the `store_run`. They are never compared.
//!
//! **Gate:** the library's (`CMAC_LIBRARY`, [`open`]) and a camera for this build
//! ([`camera_known`]). With either missing: no ring, no thread, no file read or written, no
//! event, and the render thread's hook does one relaxed load. On NVIDIA the library is held off
//! until tested, so nothing here runs there.
//!
//! **Privacy:** coordinates exist only in `area.bin` in the player's cache folder. Event 899,
//! the log and `learning.txt` carry counts only.

pub(super) mod file;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::{Acquire, Relaxed, Release}};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use cmac_gpu::whereabouts::{self, NO_CELL, Where};
use mudskipper_blackbox::payload::learning::AreaLearned;

use super::{BCPACK, MEMORY_SOURCE, Request};

/// The ring's slots: 65,536 drained every 5 s allows 13,000 requests a second.
pub(super) const RING: usize = 1 << 16;
pub(super) const SAMPLE: Duration = Duration::from_millis(100);
pub(super) const FOLD: Duration = Duration::from_secs(5);
const SAVE: Duration = Duration::from_secs(180);
/// Settled play before the run ages the map.
pub(super) const DECAY_AFTER_S: f32 = 300.0;
pub(super) const DECAY: f32 = 0.9;
/// Entries below this (after a decay) go.
pub(super) const FLOOR: f32 = 0.25;
pub(super) const KEYS_PER_CELL_MAX: usize = 2048;
pub(super) const KEYS_PER_CELL_TRIM: usize = 1792;
pub(super) const NEXT_MAX: usize = 16;
pub(super) const KEYS_MAX: usize = 4_000_000;
/// Requests asked while the place was unsettled wait this long for their epoch to settle.
pub(super) const PENDING_MAX: Duration = Duration::from_secs(60);
/// Keys the game asked for are remembered this long (A4 skips them), at most this many.
pub(super) const RECENT_KEEP: Duration = Duration::from_secs(120);
const RECENT_MAX: usize = 262_144;
/// Faster than this between two samples is a jump, not a speed.
const SPEED_MAX: f32 = 150.0;

// ---- the ring

struct Slot {
    /// (sequence + 1) << 32 | bytes; 0 while its writer writes.
    stamp: AtomicU64,
    key: AtomicU64,
    place: AtomicU64,
}

/// What the enqueue path recorded: many writers (each owns its slot through `fetch_add`), one
/// reader (the library thread).
pub(super) struct Ring {
    slots: Box<[Slot]>,
    head: AtomicU64,
    overrun: AtomicU64,
}

/// One recorded request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Seen {
    pub(super) key: u64,
    pub(super) bytes: u32,
    pub(super) cell: u32,
    pub(super) epoch: u16,
    pub(super) settled: bool,
}

impl Ring {
    pub(super) fn new(slots: usize) -> Ring {
        Ring {
            slots: (0..slots).map(|_| Slot { stamp: AtomicU64::new(0), key: AtomicU64::new(0), place: AtomicU64::new(0) }).collect(),
            head: AtomicU64::new(0),
            overrun: AtomicU64::new(0),
        }
    }

    /// Wait-free: one `fetch_add` and four stores.
    #[inline]
    pub(super) fn push(&self, key: u64, bytes: u32, place: u64) {
        let n = self.head.fetch_add(1, Relaxed);
        let slot = &self.slots[(n % self.slots.len() as u64) as usize];
        slot.stamp.store(0, Relaxed);
        slot.key.store(key, Relaxed);
        slot.place.store(place, Relaxed);
        slot.stamp.store((n + 1) << 32 | u64::from(bytes), Release);
    }

    /// Every slot written since `from`, in order; slots written over before they were read are
    /// counted in `overrun`. A slot whose writer has not finished stops the drain (read next time).
    pub(super) fn drain(&self, from: &mut u64, out: &mut Vec<Seen>) {
        let len = self.slots.len() as u64;
        let head = self.head.load(Acquire);
        if head - *from > len {
            self.overrun.fetch_add(head - *from - len, Relaxed);
            *from = head - len;
        }
        while *from < head {
            let i = *from;
            let slot = &self.slots[(i % len) as usize];
            let stamp = slot.stamp.load(Acquire);
            if stamp >> 32 != i + 1 {
                if stamp >> 32 > i + 1 {
                    // Lapped while we looked.
                    self.overrun.fetch_add(1, Relaxed);
                    *from += 1;
                    continue;
                }
                break;
            }
            let (key, place) = (slot.key.load(Relaxed), slot.place.load(Relaxed));
            if slot.stamp.load(Acquire) == stamp {
                let (cell, epoch, settled) = whereabouts::unpack(place);
                out.push(Seen { key, bytes: stamp as u32, cell, epoch, settled });
            } else {
                self.overrun.fetch_add(1, Relaxed);
            }
            *from += 1;
        }
    }

    pub(super) fn overrun(&self) -> u64 {
        self.overrun.load(Relaxed)
    }
}

// ---- the map

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct KeyRec {
    /// Visits it was asked in (decayed).
    pub(super) count: f32,
    pub(super) bytes: u32,
    /// The cell's visit it was last counted in, + 1 (0: never; RAM only).
    pub(super) last_visit: u32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct CellRec {
    pub(super) visits: f32,
    pub(super) dwell_s: f32,
    pub(super) last_run: u32,
    pub(super) keys: HashMap<u64, KeyRec>,
    /// Cells driven to next, with counts (decayed).
    pub(super) next: Vec<(u32, f32)>,
    /// This run's visits to it (RAM only).
    pub(super) visit_id: u32,
    /// Its keys most-used first, made when asked (RAM only; `None` after a change).
    pub(super) order: Option<Vec<(u64, u32)>>,
}

#[derive(Clone, Debug, Default)]
pub(super) struct AreaMap {
    /// Runs that aged it (`area_run`).
    pub(super) runs: u32,
    pub(super) cells: HashMap<u32, CellRec>,
    pub(super) total_keys: usize,
    pub(super) dirty: bool,
}

impl AreaMap {
    /// One request asked in `cell`: counted once per visit.
    pub(super) fn place(&mut self, cell: u32, key: u64, bytes: u32) {
        let rec = self.cells.entry(cell).or_default();
        let visit = rec.visit_id + 1;
        let k = rec.keys.entry(key).or_insert_with(|| {
            self.total_keys += 1;
            KeyRec::default()
        });
        k.bytes = bytes;
        if k.last_visit != visit {
            k.last_visit = visit;
            k.count += 1.0;
            rec.order = None;
        }
        if rec.keys.len() > KEYS_PER_CELL_MAX {
            let mut by: Vec<(u64, f32)> = rec.keys.iter().map(|(k, r)| (*k, r.count)).collect();
            by.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
            for (k, _) in &by[KEYS_PER_CELL_TRIM..] {
                rec.keys.remove(k);
            }
            self.total_keys -= by.len() - KEYS_PER_CELL_TRIM;
            rec.order = None;
        }
        self.dirty = true;
    }

    /// The camera entered `cell` (settled).
    pub(super) fn visit(&mut self, cell: u32, run: u32) {
        let rec = self.cells.entry(cell).or_default();
        rec.visits += 1.0;
        rec.visit_id += 1;
        rec.last_run = run;
        self.dirty = true;
    }

    /// A move from `from` to `to` within one epoch.
    pub(super) fn transition(&mut self, from: u32, to: u32) {
        let rec = self.cells.entry(from).or_default();
        match rec.next.iter_mut().find(|(c, _)| *c == to) {
            Some((_, n)) => *n += 1.0,
            None => rec.next.push((to, 1.0)),
        }
        if rec.next.len() > NEXT_MAX {
            rec.next.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
            rec.next.truncate(NEXT_MAX);
        }
        self.dirty = true;
    }

    pub(super) fn dwell(&mut self, cell: u32, s: f32) {
        if let Some(rec) = self.cells.get_mut(&cell) {
            rec.dwell_s += s;
        }
    }

    /// Ages the map once: ×[`DECAY`], entries under [`FLOOR`] go.
    pub(super) fn decay(&mut self) {
        let mut keys = 0;
        self.cells.retain(|_, rec| {
            rec.visits *= DECAY;
            rec.dwell_s *= DECAY;
            rec.keys.retain(|_, k| {
                k.count *= DECAY;
                k.count >= FLOOR
            });
            rec.next.retain_mut(|(_, n)| {
                *n *= DECAY;
                *n >= FLOOR
            });
            rec.order = None;
            keys += rec.keys.len();
            rec.visits >= FLOOR || !rec.keys.is_empty()
        });
        self.total_keys = keys;
        self.runs += 1;
        self.dirty = true;
    }

    /// Past `max` keys, the least-visited cells go; whether any did.
    pub(super) fn cap(&mut self, max: usize) -> bool {
        if self.total_keys <= max {
            return false;
        }
        let mut by: Vec<(u32, f32, f32, usize)> = self.cells.iter().map(|(c, r)| (*c, r.visits, r.dwell_s, r.keys.len())).collect();
        by.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.2.total_cmp(&b.2)).then(a.0.cmp(&b.0)));
        for (cell, _, _, n) in by {
            if self.total_keys <= max {
                break;
            }
            self.cells.remove(&cell);
            self.total_keys -= n;
        }
        self.dirty = true;
        true
    }

    /// The most keys in one cell, and the next-cell links known.
    fn most_and_links(&self) -> (usize, usize) {
        self.cells.values().fold((0, 0), |(m, l), r| (m.max(r.keys.len()), l + r.next.len()))
    }

    /// Cells with keys (the launcher's "ready for N areas").
    fn areas(&self) -> usize {
        self.cells.values().filter(|r| !r.keys.is_empty()).count()
    }
}

/// What the loading ahead asks of the area map (A3 → A4, review A A3-1), over A3's own types:
/// cells are `u32`, keys the store's short keys.
pub(super) trait Area {
    /// The keys asked for in `cell`, most-used first, with their bytes.
    fn keys_in(&mut self, cell: u32, out: &mut Vec<(u64, u32)>);
    /// The cells driven to next from `from`, with their share of the moves (0..1), most first.
    fn next_cells(&self, from: u32, out: &mut Vec<(u32, f32)>);
    /// Whether the game asked for `short` in the last `within` (A3 keeps it while it folds).
    fn recently_asked(&self, short: u64, within: Duration, now: Instant) -> bool;
}

/// The map as A4 sees it.
pub(super) struct AreaView<'a> {
    pub(super) map: &'a mut AreaMap,
    pub(super) recent: &'a HashMap<u64, Instant>,
}

impl Area for AreaView<'_> {
    fn keys_in(&mut self, cell: u32, out: &mut Vec<(u64, u32)>) {
        out.clear();
        let Some(rec) = self.map.cells.get_mut(&cell) else { return };
        let order = rec.order.get_or_insert_with(|| {
            let mut keys: Vec<(u64, f32, u32)> = rec.keys.iter().map(|(k, r)| (*k, r.count, r.bytes)).collect();
            keys.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
            keys.into_iter().map(|(k, _, b)| (k, b)).collect()
        });
        out.extend_from_slice(order);
    }

    fn next_cells(&self, from: u32, out: &mut Vec<(u32, f32)>) {
        out.clear();
        let Some(rec) = self.map.cells.get(&from) else { return };
        let total: f32 = rec.next.iter().map(|(_, n)| n).sum();
        if total <= 0.0 {
            return;
        }
        out.extend(rec.next.iter().map(|(c, n)| (*c, n / total)));
        out.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    }

    fn recently_asked(&self, short: u64, within: Duration, now: Instant) -> bool {
        self.recent.get(&short).is_some_and(|at| now.saturating_duration_since(*at) < within)
    }
}

// ---- the fold

/// This run's placing of requests (RAM only).
#[derive(Default)]
pub(super) struct Folder {
    /// Requests asked while unsettled, with when they were drained.
    pending: Vec<(Seen, Instant)>,
    /// The first settled cell of each recent epoch.
    first_settled: HashMap<u16, u32>,
    pub(super) recent: HashMap<u64, Instant>,
    pub(super) placed: u64,
    pub(super) unplaced: u64,
}

impl Folder {
    /// The place settled in `cell` in `epoch` (the sampler's view: a load's burst belongs where
    /// the camera arrives).
    pub(super) fn settled(&mut self, epoch: u16, cell: u32) {
        if cell == NO_CELL {
            return;
        }
        if self.first_settled.len() >= 64 && !self.first_settled.contains_key(&epoch) {
            self.first_settled.clear();
        }
        self.first_settled.entry(epoch).or_insert(cell);
    }

    /// Places `seen` into `map`.
    pub(super) fn fold(&mut self, map: &mut AreaMap, seen: &[Seen], now: Instant) {
        for s in seen {
            self.recent.insert(s.key, now);
            if s.settled && s.cell != NO_CELL {
                self.settled(s.epoch, s.cell);
                map.place(s.cell, s.key, s.bytes);
                self.placed += 1;
            } else {
                self.pending.push((*s, now));
            }
        }
        let first = &self.first_settled;
        let (mut placed, mut dropped) = (0, 0);
        self.pending.retain(|(s, at)| {
            if let Some(&cell) = first.get(&s.epoch) {
                map.place(cell, s.key, s.bytes);
                placed += 1;
                false
            } else if now.saturating_duration_since(*at) >= PENDING_MAX {
                dropped += 1;
                false
            } else {
                true
            }
        });
        self.placed += placed;
        self.unplaced += dropped;
        if self.recent.len() > RECENT_MAX {
            self.recent.retain(|_, at| now.saturating_duration_since(*at) < RECENT_KEEP);
            if self.recent.len() > RECENT_MAX {
                self.recent.clear();
            }
        }
    }

    /// Requests still waiting at the run's end count as unplaced.
    fn end(&mut self) {
        self.unplaced += self.pending.len() as u64;
        self.pending.clear();
    }
}

// ---- the camera's track

/// The sampler's state (the library thread's).
#[derive(Default)]
pub(super) struct Track {
    cell: u32,
    epoch: u16,
    last: Option<([f32; 3], Instant)>,
    /// Smoothed velocity, m/s.
    pub(super) vel: [f32; 2],
    /// Settled seconds this run.
    pub(super) settled_s: f32,
    pub(super) visited: HashSet<u32>,
    pub(super) moves: u64,
    pub(super) decayed: bool,
    /// The last frame seen and when it changed (a camera that stopped publishing is stale).
    frame: u64,
    frame_at: Option<Instant>,
}

impl Track {
    /// One sample: `w` the position (none: no camera), `word` the cell word.
    pub(super) fn sample(&mut self, map: &mut AreaMap, folder: &mut Folder, at: Instant, w: Option<Where>, word: u64, run: u32) {
        let Some(w) = w else {
            self.vel = [0.0; 2];
            self.last = None;
            return;
        };
        if w.frame != self.frame {
            self.frame = w.frame;
            self.frame_at = Some(at);
        }
        let (cell, epoch, settled) = whereabouts::unpack(word);
        if epoch != self.epoch || !settled || cell == NO_CELL {
            self.epoch = epoch;
            self.cell = NO_CELL;
            self.vel = [0.0; 2];
            self.last = None;
            return;
        }
        folder.settled(epoch, cell);
        let dt = self.last.map_or(0.0, |(_, t)| at.saturating_duration_since(t).as_secs_f32());
        if cell != self.cell {
            if self.cell != NO_CELL {
                map.transition(self.cell, cell);
                self.moves += 1;
            }
            map.visit(cell, run);
            self.visited.insert(cell);
            self.cell = cell;
        } else {
            map.dwell(cell, dt);
        }
        if let Some((p, _)) = self.last
            && dt > 0.0
        {
            let v = [(w.pos[0] - p[0]) / dt, (w.pos[1] - p[1]) / dt];
            if v[0].hypot(v[1]) <= SPEED_MAX {
                let k = 1.0 - (-dt / 0.5).exp();
                self.vel = [self.vel[0] + (v[0] - self.vel[0]) * k, self.vel[1] + (v[1] - self.vel[1]) * k];
            }
        }
        self.settled_s += dt;
        self.last = Some((w.pos, at));
    }

    /// Speed (m/s) and heading (65,536 a turn).
    pub(super) fn motion(&self) -> (f32, u16) {
        let speed = self.vel[0].hypot(self.vel[1]);
        let turn = self.vel[1].atan2(self.vel[0]) / std::f32::consts::TAU;
        (speed, (turn.rem_euclid(1.0) * 65_536.0) as u32 as u16)
    }

    /// The camera for A4: the position, the settled cell and velocity; none while unsettled, or
    /// when no frame came for a second.
    pub(super) fn camera(&self, w: Option<Where>, at: Instant) -> Option<super::prefetch::Camera> {
        let w = w?;
        if self.cell == NO_CELL || self.frame_at.is_none_or(|t| at.saturating_duration_since(t) > Duration::from_secs(1)) {
            return None;
        }
        Some(super::prefetch::Camera { pos: [w.pos[0], w.pos[1]], cell: self.cell, vel: self.vel })
    }
}

// ---- the gate and the thread

struct Opened {
    dir: PathBuf,
    library: bool,
}

static OPENED: OnceLock<Opened> = OnceLock::new();
/// The enqueue path records (one relaxed load while off).
static ON: AtomicBool = AtomicBool::new(false);
static RING_: OnceLock<Ring> = OnceLock::new();
static STOP: AtomicBool = AtomicBool::new(false);
static ENDED: AtomicBool = AtomicBool::new(false);
static THREAD: Mutex<Option<std::thread::JoinHandle<()>>> = Mutex::new(None);
/// Cells with keys, for `learning.txt` (the launcher's "ready for N areas").
static AREAS: AtomicU64 = AtomicU64::new(0);

/// The store's folder and the library's gate, read once (`dstorage::use_cache`). Makes nothing.
pub(super) fn open(dir: PathBuf, library: bool) {
    let _ = OPENED.set(Opened { dir, library });
}

/// The store's folder (`area.bin`, `prefetch.bin`), with the library on.
pub(super) fn dir() -> Option<PathBuf> {
    OPENED.get().filter(|o| o.library).map(|o| o.dir.clone())
}

/// Whether the area map would run if the camera is known (the library is on).
pub(super) fn wanted() -> bool {
    OPENED.get().is_some_and(|o| o.library)
}

/// Before the title runs (`apps/cmac` `run`): whether the camera can be read on this build.
/// With the library on and a camera, the ring is made, the render thread is asked for the
/// position and the `cmac-library` thread starts (the loading ahead with it, if it is on).
pub(super) fn camera_known(known: bool, build_hex: &str) {
    let Some(opened) = OPENED.get().filter(|o| o.library) else { return };
    let prefetch = super::prefetch::decide(known);
    if !known {
        tracing::info!("area map: off: no camera for this build (the loading ahead with it)");
        mudskipper_blackbox::set_meta("library.area", "off: no camera for this build");
        return;
    }
    if RING_.get().is_some() {
        return;
    }
    let ring = RING_.get_or_init(|| Ring::new(RING));
    let dir = opened.dir.clone();
    let build = file::build_id(build_hex);
    let started = std::thread::Builder::new().name("cmac-library".into()).spawn(move || {
        crate::modules::placement::background_thread();
        background();
        run(Library::start(dir, build, ring, prefetch));
    });
    match started {
        Ok(handle) => {
            *THREAD.lock().unwrap_or_else(|e| e.into_inner()) = Some(handle);
            ON.store(true, Relaxed);
            whereabouts::set_wanted(true);
            super::add_learning_status(status);
            mudskipper_blackbox::set_meta("library.area", "on");
            mudskipper_blackbox::set_meta("library.area_cell_m", "64");
        }
        Err(e) => tracing::warn!(%e, "area map: its thread did not start; off"),
    }
}

/// Windows' background mode for this thread: low processor, I/O and memory priority, so the
/// game's reads on the same drive go first.
fn background() {
    use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN};
    // SAFETY: the calling thread's pseudo handle.
    if unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN) } == 0 {
        tracing::debug!("cmac-library: background mode refused");
    }
}

/// The enqueue path (the title's thread): a BCPack request from a file goes into the ring with
/// the camera's cell word. One relaxed load while off.
#[inline]
pub(super) fn requested(request: &Request) {
    if !ON.load(Relaxed) {
        return;
    }
    record(request);
}

#[cold]
fn record(request: &Request) {
    if request.options & BCPACK == 0 || request.options & MEMORY_SOURCE != 0 || request.file_source().is_none() {
        return;
    }
    let (Some(ring), Some(file)) = (RING_.get(), super::file_id(request)) else { return };
    let key = super::store::Key::of(file, request);
    ring.push(super::store::short_key(&key), request.destination_size, whereabouts::cell_word());
}

/// The run's end, before the black box stops (`dstorage::library_at_exit`): the thread's last
/// fold, save and event 899 (the loading ahead's last minute and history with it). Waits at
/// most 2 s for it. Nothing with the area map off; once only.
pub(super) fn end_of_run() {
    if !ON.swap(false, Relaxed) || ENDED.swap(true, Relaxed) {
        return;
    }
    whereabouts::set_wanted(false);
    STOP.store(true, Release);
    let Some(handle) = THREAD.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
    handle.thread().unpark();
    let began = Instant::now();
    while !handle.is_finished() && began.elapsed() < Duration::from_secs(2) {
        std::thread::sleep(Duration::from_millis(5));
    }
    if handle.is_finished() {
        let _ = handle.join();
    } else {
        tracing::warn!("area map: its thread did not end within 2 s; the last learning may be lost");
    }
}

/// `learning.txt`'s lines (counts only).
fn status(lines: &mut Vec<(&'static str, String)>) {
    lines.push(("areas", AREAS.load(Relaxed).to_string()));
    if let Some(pct) = super::prefetch::warm_hit_pct() {
        lines.push(("warm_hit_pct", pct.to_string()));
    }
}

/// The `cmac-library` thread's state.
pub(super) struct Library {
    dir: PathBuf,
    build: [u8; 16],
    ring: &'static Ring,
    from: u64,
    pub(super) map: AreaMap,
    pub(super) folder: Folder,
    pub(super) track: Track,
    loaded: bool,
    fresh: bool,
    capped: bool,
    file_kib: u64,
    seen: Vec<Seen>,
    prefetch: Option<super::prefetch::Prefetch>,
}

impl Library {
    fn start(dir: PathBuf, build: [u8; 16], ring: &'static Ring, prefetch: Option<super::prefetch::Prefetch>) -> Library {
        let (map, loaded, why) = file::load(&dir, &build);
        if let Some(why) = why {
            tracing::info!(why, "area map: started fresh");
        }
        let file_kib = std::fs::metadata(dir.join(file::NAME)).map_or(0, |m| m.len() >> 10);
        AREAS.store(map.areas() as u64, Relaxed);
        tracing::info!(cells = map.cells.len(), keys = map.total_keys, runs = map.runs, loaded, "area map: on");
        Library {
            dir,
            build,
            ring,
            from: 0,
            map,
            folder: Folder::default(),
            track: Track::default(),
            loaded,
            fresh: why.is_some(),
            capped: false,
            file_kib,
            seen: Vec::new(),
            prefetch,
        }
    }

    /// Drains the ring into the map.
    fn fold(&mut self, now: Instant) {
        self.seen.clear();
        self.ring.drain(&mut self.from, &mut self.seen);
        self.folder.fold(&mut self.map, &self.seen, now);
        self.capped |= self.map.cap(KEYS_MAX);
        AREAS.store(self.map.areas() as u64, Relaxed);
    }

    /// Saves the map if it changed (the file's cap applied first).
    fn save(&mut self) {
        if !self.map.dirty {
            return;
        }
        let (bytes, capped) = file::encode(&self.map, &self.build, file::FILE_MAX);
        self.capped |= capped;
        match file::save(&self.dir, &bytes) {
            Ok(()) => {
                self.map.dirty = false;
                self.file_kib = bytes.len() as u64 >> 10;
                tracing::info!(
                    cells = self.map.cells.len(),
                    keys = self.map.total_keys,
                    kib = self.file_kib,
                    run = self.map.runs,
                    decayed = self.track.decayed,
                    "area map: saved"
                );
            }
            Err(e) => tracing::warn!(%e, "area map: not saved"),
        }
    }

    /// Event 899 (counts only).
    pub(super) fn event(&self, last: bool) -> AreaLearned {
        let (most, links) = self.map.most_and_links();
        let (placed, unplaced) = (self.folder.placed, self.folder.unplaced);
        AreaLearned {
            last,
            loaded: self.loaded,
            fresh: self.fresh,
            decayed: self.track.decayed,
            capped: self.capped,
            overrun: self.ring.overrun() > 0,
            unplaced: unplaced * 20 > placed + unplaced,
            camera: true,
            cells: self.map.cells.len() as u64,
            visited: self.track.visited.len() as u64,
            keys: self.map.total_keys as u64,
            keys_most: most as u64,
            file_kib: self.file_kib,
            placed,
            moves: self.track.moves,
            links: links as u64,
        }
    }

    fn note(&self) -> String {
        format!(
            "overrun={}; unplaced={}; area_run={}; settled_s={:.0}",
            self.ring.overrun(),
            self.folder.unplaced,
            self.map.runs,
            self.track.settled_s
        )
    }

    /// One 100 ms step: sample, and the loading ahead's tick.
    fn step(&mut self, now: Instant) {
        let (w, word) = (whereabouts::now(), whereabouts::cell_word());
        let run = self.map.runs + 1;
        self.track.sample(&mut self.map, &mut self.folder, now, w, word, run);
        let (speed, heading) = self.track.motion();
        whereabouts::set_motion(speed, heading);
        if !self.track.decayed && self.track.settled_s >= DECAY_AFTER_S {
            self.map.decay();
            self.track.decayed = true;
        }
        if let Some(p) = self.prefetch.as_mut() {
            let camera = self.track.camera(w, now);
            let mut view = AreaView { map: &mut self.map, recent: &self.folder.recent };
            p.tick(now, camera, &super::prefetch::Engine, &mut view, &super::prefetch::Store);
        }
    }
}

fn run(mut lib: Library) {
    let began = Instant::now();
    let (mut folded, mut saved) = (began, began);
    while !STOP.load(Acquire) {
        let now = Instant::now();
        lib.step(now);
        if now.saturating_duration_since(folded) >= FOLD {
            folded = now;
            lib.fold(now);
        }
        if now.saturating_duration_since(saved) >= SAVE {
            saved = now;
            lib.save();
            super::bb::event(AreaLearned::KIND, lib.event(false).event(), Some(lib.note()));
        }
        let left = SAMPLE.saturating_sub(now.elapsed()).max(Duration::from_millis(20));
        std::thread::park_timeout(left);
    }
    let now = Instant::now();
    lib.fold(now);
    lib.folder.end();
    lib.save();
    super::bb::event(AreaLearned::KIND, lib.event(true).event(), Some(lib.note()));
    if let Some(p) = lib.prefetch.as_mut() {
        p.finish(now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(key: u64, cell: u32, epoch: u16, settled: bool) -> Seen {
        Seen { key, bytes: 1000, cell, epoch, settled }
    }

    #[test]
    fn the_ring_drains_in_order_counts_overrun_and_waits_for_a_writer() {
        let ring = Ring::new(16);
        let (mut from, mut out) = (0, Vec::new());
        for k in 1..=10 {
            ring.push(k, 1, 0);
        }
        ring.drain(&mut from, &mut out);
        assert_eq!(out.iter().map(|s| s.key).collect::<Vec<_>>(), (1..=10).collect::<Vec<_>>());
        out.clear();
        for k in 0..21 {
            ring.push(100 + k, 1, 0);
        }
        ring.drain(&mut from, &mut out);
        assert_eq!(out.len(), 16, "the last 16");
        assert_eq!(out[0].key, 105);
        assert_eq!(ring.overrun(), 5);
        out.clear();
        // A writer mid-write: its stamp is 0.
        ring.push(7, 1, 0);
        let n = ring.head.load(Relaxed) - 1;
        ring.slots[(n % 16) as usize].stamp.store(0, Relaxed);
        ring.drain(&mut from, &mut out);
        assert!(out.is_empty());
        ring.slots[(n % 16) as usize].stamp.store((n + 1) << 32 | 1, Relaxed);
        ring.drain(&mut from, &mut out);
        assert_eq!(out.iter().map(|s| s.key).collect::<Vec<_>>(), [7]);
        let place = 3u64 << 48 | 1 << 32 | 0x8000_8001;
        ring.push(9, 44, place);
        out.clear();
        ring.drain(&mut from, &mut out);
        assert_eq!(out, [Seen { key: 9, bytes: 44, cell: 0x8000_8001, epoch: 3, settled: true }]);
    }

    #[test]
    fn a_key_counts_once_per_visit() {
        let mut map = AreaMap::default();
        let c = whereabouts::cell_at(1, 2);
        map.visit(c, 1);
        for _ in 0..10 {
            map.place(c, 5, 100);
        }
        assert_eq!(map.cells[&c].keys[&5].count, 1.0);
        map.visit(c, 1);
        map.place(c, 5, 100);
        assert_eq!(map.cells[&c].keys[&5].count, 2.0);
        assert_eq!(map.total_keys, 1);
    }

    #[test]
    fn unsettled_requests_go_to_their_epochs_first_settled_cell_or_are_dropped() {
        let (mut map, mut f) = (AreaMap::default(), Folder::default());
        let t = Instant::now();
        let c = whereabouts::cell_at(3, 3);
        f.fold(&mut map, &[seen(1, NO_CELL, 4, false), seen(2, c, 4, false)], t);
        assert!(map.cells.is_empty());
        f.fold(&mut map, &[seen(3, c, 4, true)], t + Duration::from_secs(5));
        assert_eq!(map.cells[&c].keys.len(), 3, "the load's burst belongs where it settled");
        f.fold(&mut map, &[seen(4, NO_CELL, 5, false)], t);
        f.fold(&mut map, &[], t + PENDING_MAX);
        assert_eq!((f.placed, f.unplaced), (3, 1));
        assert!(f.recent.contains_key(&4), "asked, placed or not");
    }

    #[test]
    fn moves_count_within_an_epoch_not_across_a_teleport() {
        let (mut map, mut f, mut t) = (AreaMap::default(), Folder::default(), Track::default());
        let at = Instant::now();
        let w = |x: f32, frame| Some(Where { pos: [x, 0.0, 0.0], frame });
        let word = |cell: u32, epoch: u64| epoch << 48 | 1 << 32 | u64::from(cell);
        let (a, b, c) = (whereabouts::cell_at(0, 0), whereabouts::cell_at(1, 0), whereabouts::cell_at(9, 0));
        t.sample(&mut map, &mut f, at, w(1.0, 1), word(a, 0), 1);
        t.sample(&mut map, &mut f, at + SAMPLE, w(65.0, 2), word(b, 0), 1);
        t.sample(&mut map, &mut f, at + SAMPLE * 2, w(600.0, 3), word(c, 1), 1);
        assert_eq!((t.moves, map.cells[&a].next.clone()), (1, vec![(b, 1.0)]));
        assert!(map.cells.get(&b).is_none_or(|r| r.next.is_empty()), "no move across the teleport");
        assert_eq!(t.visited.len(), 2);
        // Velocity follows positions: 64 m in 0.1 s is over the limit, a jump.
        assert_eq!(t.vel, [0.0, 0.0]);
    }

    #[test]
    fn speed_and_heading_follow_the_camera() {
        let (mut map, mut f, mut t) = (AreaMap::default(), Folder::default(), Track::default());
        let at = Instant::now();
        let c = whereabouts::cell_at(0, 0);
        for i in 0..40u32 {
            let w = Some(Where { pos: [0.0, i as f32 * 2.0 * 0.1, 0.0], frame: u64::from(i) + 1 });
            t.sample(&mut map, &mut f, at + SAMPLE * i, w, 1 << 32 | u64::from(c), 1);
        }
        let (speed, heading) = t.motion();
        assert!((speed - 2.0).abs() < 0.05, "{speed}");
        assert!((i32::from(heading) - 16_384).abs() < 50, "north is a quarter turn: {heading}");
        assert!(t.camera(Some(Where { pos: [0.0; 3], frame: 40 }), at + SAMPLE * 39).is_some());
        assert!(t.camera(Some(Where { pos: [0.0; 3], frame: 40 }), at + SAMPLE * 39 + Duration::from_secs(2)).is_none(), "stale");
    }

    #[test]
    fn decay_ages_drops_small_entries_and_counts_the_run() {
        let mut map = AreaMap::default();
        let (a, b) = (whereabouts::cell_at(0, 0), whereabouts::cell_at(0, 1));
        map.visit(a, 1);
        map.place(a, 1, 10);
        map.cells.get_mut(&a).unwrap().keys.get_mut(&1).unwrap().count = 0.27;
        map.place(a, 2, 10);
        map.cells.get_mut(&a).unwrap().keys.get_mut(&2).unwrap().count = 4.0;
        map.transition(a, b);
        map.visit(b, 1);
        map.cells.get_mut(&b).unwrap().visits = 0.2;
        map.decay();
        let rec = &map.cells[&a];
        assert_eq!(rec.keys.len(), 1);
        assert!((rec.keys[&2].count - 3.6).abs() < 1e-5);
        assert!((rec.visits - 0.9).abs() < 1e-5);
        assert_eq!(rec.next, vec![(b, 0.9)]);
        assert!(!map.cells.contains_key(&b), "a faded cell with no keys goes");
        assert_eq!((map.runs, map.total_keys), (1, 1));
    }

    #[test]
    fn caps_keep_the_most_counted_keys_and_the_most_visited_cells() {
        let mut map = AreaMap::default();
        let c = whereabouts::cell_at(0, 0);
        for k in 0..3000u64 {
            map.place(c, k, 1);
            // (A new key in a full cell may be trimmed at once: it has the lowest count.)
            if let Some(r) = map.cells.get_mut(&c).unwrap().keys.get_mut(&k) {
                r.count = k as f32;
            }
        }
        let rec = &map.cells[&c];
        assert!(rec.keys.len() <= KEYS_PER_CELL_MAX && rec.keys.len() >= KEYS_PER_CELL_TRIM);
        assert!(rec.keys.contains_key(&2999) && !rec.keys.contains_key(&0));
        assert_eq!(map.total_keys, rec.keys.len());
        let mut map = AreaMap::default();
        for i in 0..10 {
            let cell = whereabouts::cell_at(i, 0);
            for _ in 0..i {
                map.visit(cell, 1);
            }
            for k in 0..10 {
                map.place(cell, u64::from(i as u32) * 100 + k, 1);
            }
        }
        assert!(map.cap(50));
        assert_eq!(map.total_keys, 50);
        assert!(map.cells.contains_key(&whereabouts::cell_at(9, 0)) && !map.cells.contains_key(&whereabouts::cell_at(0, 0)));
        assert!(!map.cap(50));
    }

    #[test]
    fn the_view_gives_keys_most_used_first_shares_and_recent_asks() {
        let mut map = AreaMap::default();
        let (a, b, c) = (whereabouts::cell_at(0, 0), whereabouts::cell_at(1, 0), whereabouts::cell_at(0, 1));
        map.place(a, 1, 10);
        map.visit(a, 1);
        map.place(a, 2, 20);
        map.visit(a, 1);
        map.place(a, 2, 20);
        map.transition(a, b);
        map.transition(a, b);
        map.transition(a, b);
        map.transition(a, c);
        let now = Instant::now();
        let recent = HashMap::from([(2u64, now)]);
        let mut view = AreaView { map: &mut map, recent: &recent };
        let mut keys = Vec::new();
        view.keys_in(a, &mut keys);
        assert_eq!(keys, [(2, 20), (1, 10)]);
        let mut next = Vec::new();
        view.next_cells(a, &mut next);
        assert_eq!(next, [(b, 0.75), (c, 0.25)]);
        assert!(view.recently_asked(2, RECENT_KEEP, now + Duration::from_secs(10)));
        assert!(!view.recently_asked(2, RECENT_KEEP, now + RECENT_KEEP));
        assert!(!view.recently_asked(1, RECENT_KEEP, now));
    }

    #[test]
    fn area_bin_round_trips_deterministically_and_bad_files_start_fresh() {
        let mut map = AreaMap { runs: 3, ..AreaMap::default() };
        for i in -3..3 {
            let cell = whereabouts::cell_at(i, -i);
            map.visit(cell, 2);
            for k in 0..5u64 {
                map.place(cell, (i + 10) as u64 * 1000 + k, 4096 + k as u32);
            }
            map.transition(cell, whereabouts::cell_at(i + 1, 0));
        }
        let build = file::build_id("00112233445566778899aabbccddeeff00");
        let (bytes, capped) = file::encode(&map, &build, file::FILE_MAX);
        assert!(!capped);
        assert_eq!(file::encode(&map, &build, file::FILE_MAX).0, bytes, "deterministic");
        let back = file::decode(&bytes, &build).expect("reads back");
        assert_eq!((back.runs, back.cells.len(), back.total_keys), (3, map.cells.len(), map.total_keys));
        for (id, rec) in &map.cells {
            let b = &back.cells[id];
            assert_eq!((b.visits, b.last_run, b.next.len()), (rec.visits, rec.last_run, rec.next.len()));
            for (k, r) in &rec.keys {
                assert!((b.keys[k].count - r.count).abs() <= 1.0 / 16.0);
                assert_eq!(b.keys[k].bytes, r.bytes);
            }
        }
        assert_eq!(file::decode(&bytes, &file::build_id("ff")).err(), Some("another game build"));
        let mut flipped = bytes.clone();
        *flipped.last_mut().unwrap() ^= 1;
        assert_eq!(file::decode(&flipped, &build).err(), Some("damaged (CRC)"));
        let mut other = bytes.clone();
        other[16] = 9;
        assert_eq!(file::decode(&other, &build).err(), Some("another format"));
        assert_eq!(file::decode(b"short", &build).err(), Some("not an area map"));
        for n in 0..bytes.len() {
            assert!(file::decode(&bytes[..n], &build).is_err(), "a cut file at {n}");
        }
        // The file cap keeps the most-visited cells.
        let (small, capped) = file::encode(&map, &build, file::HEADER + 2 * (28 + 5 * 16 + 8));
        assert!(capped);
        assert_eq!(file::decode(&small, &build).expect("valid").cells.len(), 2);
    }

    #[test]
    fn save_writes_new_then_renames_and_load_removes_a_leftover() {
        let dir = std::env::temp_dir().join(format!("cmac-area-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let build = [7u8; 16];
        let (map, loaded, why) = file::load(&dir, &build);
        assert!(map.cells.is_empty() && !loaded && why.is_none(), "no file: fresh, no reason");
        let mut map = AreaMap::default();
        map.place(whereabouts::cell_at(1, 1), 9, 9);
        file::save(&dir, &file::encode(&map, &build, file::FILE_MAX).0).unwrap();
        std::fs::write(dir.join("area.bin.new"), b"half").unwrap();
        let (back, loaded, _) = file::load(&dir, &build);
        assert!(loaded && back.total_keys == 1);
        assert!(!dir.join("area.bin.new").exists());
        std::fs::write(dir.join("area.bin"), b"junk").unwrap();
        assert_eq!(file::load(&dir, &build).2, Some("not an area map"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Off: no ring, no thread, nothing recorded, no file.
    #[test]
    fn off_makes_nothing() {
        assert!(!ON.load(Relaxed));
        assert!(RING_.get().is_none());
        assert!(THREAD.lock().unwrap().is_none());
    }
}
