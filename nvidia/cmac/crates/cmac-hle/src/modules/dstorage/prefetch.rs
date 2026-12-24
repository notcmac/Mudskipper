//! Loading ahead (the learning plan's A4, 2026-12-23): on the `cmac-library` thread, after the
//! area map's sample ([`super::area`]), every 100 ms, the store records the next likely cells
//! need are read into the warm set in RAM ([`super::warm`]); when the game then asks,
//! `execute` copies from memory. The game still decides everything it asks for: this never
//! makes a request of its own and never takes a DirectStorage worker.
//!
//! - **Which cells:** the camera's cell; standing, its 8 neighbours; moving, the cells along
//!   the heading up to speed × 3 s (128-512 m) with one cell either side; and the cells the
//!   area map says usually come next ([`choose_cells`]). At most 24.
//! - **Which keys:** each cell's keys most-used first (BCPack only in v1), skipping those warm,
//!   asked by the game in the last 120 s (very likely on the card), or no longer in the store.
//! - **Yields:** no tick without a camera, while the PC is short of memory (the set is emptied),
//!   while a game read **waits** for a worker (checked before every read too), or while
//!   pipelines are built in bulk, the compiler is busy or the card is full
//!   (`cmac_gpu::cardmem::prefetch_quiet`). One read at a time, in Windows' background mode
//!   (low I/O priority), at most 24 MiB a tick.
//! - **Turns itself down** when over half of what it read in a minute went unused (and back up
//!   after two good minutes).
//! - **Budget by RAM** ([`tier_bytes`]): 2 GiB on a 64 GB PC, 1 GiB at 32, 512 MiB at 24,
//!   nothing at 16 GB or less (then it is off).
//!
//! **Black box** (counts only): 900 `prefetch_minute` and 902 `prefetch_more` each minute and at
//! the end (with a note: landed early, i.e. warm hits and their mean lead; landed late, i.e.
//! raced; unused; used; bad; refused; released), 906 `prefetch_state` at the start.
//! `prefetch.bin` in the store's folder keeps the last 16 runs' figures for "faster each time".
//!
//! **Switch:** `CMAC_LIBRARY_PREFETCH` (`1` or unset: by the RAM tier; `0`: off; there is no MiB
//! value), resolved by `cmac_gpu::new_work` as `Part::LibraryPrefetch`: held with the library
//! (`NOT_YET_ON_AMD` until Gate A, `NOT_YET_ON_NVIDIA` until tested). Its plan: removed at 2.4
//! if unused. Off: no warm set, `execute` does one relaxed load more.
//!
//! **Gate 0 (2026-12-23):** store hits took about 0.03 ms of worker time at p50, so the Windows
//! file cache already serves most of them; this part's gain must be measured at Gate A (the
//! warm-hit and waste figures above are for that).

use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

use cmac_gpu::whereabouts::{self, CELL_M, NO_CELL};
use mudskipper_blackbox::payload::learning::{PrefetchMinute, PrefetchMore, PrefetchState};

use super::area::Area;
use super::store::{self, Key, Unread};
use super::warm::{Warm, WarmEntry};

pub(super) const MAX_CELLS: usize = 24;
/// Bytes read ahead at most each tick (240 MiB/s).
pub(super) const RATE_BYTES: u64 = 24 << 20;
/// A record larger than this is never warmed.
pub(super) const ENTRY_MAX: u32 = 16 << 20;
/// Unserved entries whose cell is not wanted for this long go (waste).
pub(super) const STALE: Duration = Duration::from_secs(30);
/// Served entries go after this long (used).
pub(super) const SERVED_KEEP: Duration = Duration::from_secs(10);
const MINUTE: Duration = Duration::from_secs(60);
/// Speeds under this count as standing.
const SLOW: f32 = 3.0;
/// Above this the most likely next cell's own next cells count too.
const FAST: f32 = 15.0;
const SHARE_MIN: f32 = 0.15;
const HISTORY: &str = "prefetch.bin";
const HISTORY_MAGIC: &[u8; 16] = b"cmac prefetch\0\0\0";
const HISTORY_KEEP: usize = 16;
const HISTORY_REC: usize = 24;

/// The warm set's bytes by installed RAM (`total_ram_gib` reports 63/31/23/15 for 64/32/24/16
/// GB): nothing at 16 GB and below, or unknown. Pure.
pub(super) fn tier_bytes(ram_gib: Option<u64>) -> usize {
    match ram_gib {
        Some(48..) => 2048 << 20,
        Some(28..) => 1024 << 20,
        Some(20..) => 512 << 20,
        _ => 0,
    }
}

/// 900's and 906's tier field: 0 none, 1 512 MiB, 2 1 GiB, 3 2 GiB.
fn tier_code(bytes: usize) -> u8 {
    match bytes >> 20 {
        2048.. => 3,
        1024.. => 2,
        1.. => 1,
        _ => 0,
    }
}

/// Where the camera is, for one tick (from the area map's track).
#[derive(Clone, Copy, Debug)]
pub(super) struct Camera {
    pub(super) pos: [f32; 2],
    pub(super) cell: u32,
    pub(super) vel: [f32; 2],
}

/// Scores: the higher one stays for a place seen twice ("max"), or they add ("sum").
fn put(out: &mut Vec<(u32, f32)>, cell: u32, score: f32, sum: bool) {
    if cell == NO_CELL {
        return;
    }
    match out.iter_mut().find(|(c, _)| *c == cell) {
        Some((_, s)) if sum => *s += score,
        Some((_, s)) => *s = s.max(score),
        None => out.push((cell, score)),
    }
}

/// The cells to warm, best first, at most [`MAX_CELLS`] (fewer when turned down: `level` 1
/// halves the look-ahead and the count, 2 quarters them). `next` gives the learned next cells
/// with their shares. Pure.
pub(super) fn choose_cells(cam: Camera, level: u8, next: &mut dyn FnMut(u32, &mut Vec<(u32, f32)>), out: &mut Vec<(u32, f32)>) {
    out.clear();
    let Some((cx, cy)) = whereabouts::cell_xy(cam.cell) else { return };
    put(out, cam.cell, 1.0, false);
    let speed = cam.vel[0].hypot(cam.vel[1]);
    if speed < SLOW {
        for (dx, dy) in [(-1, -1), (0, -1), (1, -1), (-1, 0), (1, 0), (-1, 1), (0, 1), (1, 1)] {
            put(out, whereabouts::cell_at(i32::from(cx) + dx, i32::from(cy) + dy), 0.6, false);
        }
    } else {
        let top = (8.0 * CELL_M / f32::from(1u8 << level.min(2))).max(2.0 * CELL_M);
        let horizon = (speed * 3.0).clamp(2.0 * CELL_M, top);
        let u = [cam.vel[0] / speed, cam.vel[1] / speed];
        let side = [-u[1] * CELL_M, u[0] * CELL_M];
        let mut t = CELL_M / 2.0;
        while t <= horizon {
            let p = [cam.pos[0] + u[0] * t, cam.pos[1] + u[1] * t];
            let s = 0.9 * (1.0 - t / horizon) + 0.1;
            put(out, whereabouts::cell_of(p[0], p[1]), s, false);
            put(out, whereabouts::cell_of(p[0] + side[0], p[1] + side[1]), 0.7 * s, false);
            put(out, whereabouts::cell_of(p[0] - side[0], p[1] - side[1]), 0.7 * s, false);
            t += CELL_M / 2.0;
        }
    }
    let mut learned = Vec::new();
    next(cam.cell, &mut learned);
    for &(c, share) in learned.iter().filter(|(_, s)| *s >= SHARE_MIN) {
        put(out, c, 0.8 * share, true);
    }
    if speed > FAST
        && let Some(&(first, share1)) = learned.first().filter(|(_, s)| *s >= SHARE_MIN)
    {
        let mut two = Vec::new();
        next(first, &mut two);
        for &(c, share2) in two.iter().filter(|(c, s)| *s >= SHARE_MIN && *c != cam.cell) {
            put(out, c, 0.5 * share1 * share2, true);
        }
    }
    out.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    out.truncate(MAX_CELLS >> level.min(2));
}

/// The engine's signals a tick yields to (fakes in the tests).
pub(super) trait Signals {
    fn memory_short(&self) -> bool;
    fn reads_waiting(&self) -> bool;
    /// The world shows and nothing is being built in bulk (`prefetch_quiet`).
    fn quiet(&self) -> bool;
}

/// The store, by key (fakes in the tests).
pub(super) trait Records {
    fn key_of(&self, short: u64) -> Option<Key>;
    /// The record of `key`, checked (`store::read_owned`): the record and where its bytes start.
    fn read(&self, key: &Key) -> Result<(Vec<u8>, usize), Unread>;
}

/// The engine's own signals.
pub(super) struct Engine;

impl Signals for Engine {
    fn memory_short(&self) -> bool {
        super::reclaim::short_now()
    }

    fn reads_waiting(&self) -> bool {
        super::READS_WAITING.load(Relaxed) > 0
    }

    fn quiet(&self) -> bool {
        cmac_gpu::overlay::toast_achievement::world_shown() && cmac_gpu::cardmem::prefetch_quiet()
    }
}

/// The disk store.
pub(super) struct Store;

impl Records for Store {
    fn key_of(&self, short: u64) -> Option<Key> {
        store::key_of_short(short)
    }

    fn read(&self, key: &Key) -> Result<(Vec<u8>, usize), Unread> {
        store::read_owned(key, None).map(store::Owned::into_parts)
    }
}

/// 902's pause lanes ([`mudskipper_blackbox::payload::learning::PREFETCH_PAUSES`]); compaction
/// (lane 4) never pauses it (review A A4-5: a compaction never moves a live record in a run).
const PAUSE_CAMERA: usize = 0;
const PAUSE_MEMORY: usize = 1;
const PAUSE_WAITING: usize = 2;
const PAUSE_PREPARING: usize = 3;

/// One run's figures for `prefetch.bin`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct RunFigures {
    pub(super) run: u32,
    pub(super) warm_hits: u32,
    pub(super) store_not_warm: u32,
    pub(super) read_mib: u32,
    pub(super) waste_mib: u32,
}

impl RunFigures {
    /// Its warm-hit ‰ (of the store's answers it could have given).
    pub(super) fn permille(&self) -> u64 {
        (u64::from(self.warm_hits) * 1000).checked_div(u64::from(self.warm_hits) + u64::from(self.store_not_warm)).unwrap_or(0)
    }
}

/// `prefetch.bin`'s bytes, newest last, at most [`HISTORY_KEEP`]. Pure.
pub(super) fn history_bytes(runs: &[RunFigures]) -> Vec<u8> {
    let mut out = HISTORY_MAGIC.to_vec();
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    for r in &runs[runs.len().saturating_sub(HISTORY_KEEP)..] {
        let mut rec = Vec::with_capacity(HISTORY_REC);
        for w in [r.run, r.warm_hits, r.store_not_warm, r.read_mib, r.waste_mib] {
            rec.extend_from_slice(&w.to_le_bytes());
        }
        let crc = zlib_rs::crc32::crc32(0, &rec);
        rec.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&rec);
    }
    out
}

/// `prefetch.bin`'s runs: a torn or bad record ends the list. Pure; never panics.
pub(super) fn history_of(b: &[u8]) -> Vec<RunFigures> {
    if b.len() < 24 || b[..16] != *HISTORY_MAGIC || b[16..20] != 1u32.to_le_bytes() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for rec in b[24..].chunks_exact(HISTORY_REC) {
        let w = |i: usize| u32::from_le_bytes([rec[i * 4], rec[i * 4 + 1], rec[i * 4 + 2], rec[i * 4 + 3]]);
        if zlib_rs::crc32::crc32(0, &rec[..20]) != w(5) {
            break;
        }
        out.push(RunFigures { run: w(0), warm_hits: w(1), store_not_warm: w(2), read_mib: w(3), waste_mib: w(4) });
    }
    out
}

/// A snapshot of the warm set's counts (for the minute's difference).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Snap {
    pub(super) warm_hits: u64,
    pub(super) store_not_warm: u64,
    pub(super) raced: u64,
    pub(super) bad: u64,
    pub(super) read: u64,
    pub(super) read_bytes: u64,
    pub(super) unused: u64,
    pub(super) waste_bytes: u64,
    pub(super) used: u64,
    pub(super) released_bytes: u64,
    pub(super) refused: u64,
    pub(super) lead_ms: u64,
}

impl Snap {
    fn of(w: &Warm) -> Snap {
        let c = &w.counts;
        Snap {
            warm_hits: c.warm_hits.load(Relaxed),
            store_not_warm: c.store_not_warm.load(Relaxed),
            raced: c.raced.load(Relaxed),
            bad: c.bad.load(Relaxed),
            read: c.read.load(Relaxed),
            read_bytes: c.read_bytes.load(Relaxed),
            unused: c.unused.load(Relaxed),
            waste_bytes: c.waste_bytes.load(Relaxed),
            used: c.used.load(Relaxed),
            released_bytes: c.released_bytes.load(Relaxed),
            refused: c.refused.load(Relaxed),
            lead_ms: c.lead_ms.load(Relaxed),
        }
    }

    fn minus(&self, was: &Snap) -> Snap {
        Snap {
            warm_hits: self.warm_hits - was.warm_hits,
            store_not_warm: self.store_not_warm - was.store_not_warm,
            raced: self.raced - was.raced,
            bad: self.bad - was.bad,
            read: self.read - was.read,
            read_bytes: self.read_bytes - was.read_bytes,
            unused: self.unused - was.unused,
            waste_bytes: self.waste_bytes - was.waste_bytes,
            used: self.used - was.used,
            released_bytes: self.released_bytes - was.released_bytes,
            refused: self.refused - was.refused,
            lead_ms: self.lead_ms - was.lead_ms,
        }
    }
}

/// The turn-down after a minute: (level, good minutes in a row). Over half of at least 64 MiB
/// read ahead unused: one level down (at most 2); under a quarter for two minutes: one back. Pure.
pub(super) fn turn_down(level: u8, good: u8, read_bytes: u64, waste_bytes: u64) -> (u8, u8) {
    if read_bytes >= 64 << 20 && waste_bytes * 2 > read_bytes {
        return ((level + 1).min(2), 0);
    }
    if waste_bytes * 4 < read_bytes || read_bytes == 0 {
        let good = good.saturating_add(1);
        if good >= 2 && level > 0 {
            return (level - 1, 0);
        }
        return (level, good);
    }
    (level, 0)
}

/// The run's loading ahead (the library thread's).
pub(super) struct Prefetch {
    warm: &'static Warm,
    dir: PathBuf,
    tier: u8,
    run: u32,
    history: Vec<RunFigures>,
    level: u8,
    good: u8,
    pauses: [u64; 5],
    ticks: u64,
    minute_at: Option<Instant>,
    was: Snap,
    began: Snap,
    cells: Vec<(u32, f32)>,
    keys: Vec<(u64, u32)>,
}

static STARTED: OnceLock<()> = OnceLock::new();

/// Whether the loading ahead runs in this run (the library is on; `camera`: the area map has a
/// camera), with event 906 either way. Reads `CMAC_LIBRARY_PREFETCH` through `new_work` only.
pub(super) fn decide(camera: bool) -> Option<Prefetch> {
    use cmac_gpu::new_work::{Part, on_before_host};
    let budget = tier_bytes(super::total_ram_gib());
    let dir = super::area::dir()?;
    let history = history_of(&std::fs::read(dir.join(HISTORY)).unwrap_or_default());
    let why = match () {
        _ if !on_before_host(Part::LibraryPrefetch) => 2,
        _ if !camera => 4,
        _ if budget == 0 => 3,
        _ => 0,
    };
    let run = store::snap().run as u32;
    let mut runs = [0u64; 4];
    for (slot, r) in runs.iter_mut().zip(history.iter().rev()) {
        *slot = r.permille();
    }
    let state = PrefetchState { tier: tier_code(budget), why, budget_mib: (budget >> 20) as u64, runs, run: u64::from(run) };
    super::bb::event(PrefetchState::KIND, state.event(), None);
    tracing::info!(
        why = mudskipper_blackbox::payload::learning::PREFETCH_WHY[why as usize],
        budget_mib = budget >> 20,
        "loading ahead (CMAC_LIBRARY_PREFETCH: 1 by the PC's RAM, 0 off)"
    );
    if why != 0 || STARTED.set(()).is_err() {
        return None;
    }
    let warm = super::warm::turn_on(budget);
    let began = Snap::of(warm);
    Some(Prefetch {
        warm,
        dir,
        tier: tier_code(budget),
        run,
        history,
        level: 0,
        good: 0,
        pauses: [0; 5],
        ticks: 0,
        minute_at: None,
        was: began,
        began,
        cells: Vec::new(),
        keys: Vec::new(),
    })
}

/// This run's warm-hit % so far (`learning.txt`'s `warm_hit_pct`), with the loading ahead on.
pub(super) fn warm_hit_pct() -> Option<u64> {
    let c = &super::warm::on()?.counts;
    let (hits, not) = (c.warm_hits.load(Relaxed), c.store_not_warm.load(Relaxed));
    (hits * 100).checked_div(hits + not)
}

impl Prefetch {
    /// A prefetch over `warm` for the tests.
    #[cfg(test)]
    fn for_test(warm: &'static Warm) -> Prefetch {
        Prefetch {
            warm,
            dir: PathBuf::new(),
            tier: 3,
            run: 1,
            history: Vec::new(),
            level: 0,
            good: 0,
            pauses: [0; 5],
            ticks: 0,
            minute_at: None,
            was: Snap::default(),
            began: Snap::default(),
            cells: Vec::new(),
            keys: Vec::new(),
        }
    }

    /// One tick: yield, choose the cells, read their keys ahead one at a time. Returns the
    /// records read.
    pub(super) fn tick(&mut self, now: Instant, cam: Option<Camera>, sig: &impl Signals, area: &mut dyn Area, rec: &impl Records) -> usize {
        if self.minute_at.is_none() {
            self.minute_at = Some(now);
        }
        if self.minute_at.is_some_and(|at| now.saturating_duration_since(at) >= MINUTE) {
            self.minute(now);
        }
        self.ticks += 1;
        let Some(cam) = cam else {
            self.pauses[PAUSE_CAMERA] += 1;
            self.warm.sweep(now, &|_| None, STALE, SERVED_KEEP);
            return 0;
        };
        if sig.memory_short() {
            self.pauses[PAUSE_MEMORY] += 1;
            self.warm.release();
            return 0;
        }
        if sig.reads_waiting() {
            self.pauses[PAUSE_WAITING] += 1;
            return 0;
        }
        if !sig.quiet() {
            self.pauses[PAUSE_PREPARING] += 1;
            return 0;
        }
        let mut cells = std::mem::take(&mut self.cells);
        choose_cells(cam, self.level, &mut |c, out| area.next_cells(c, out), &mut cells);
        let scores: HashMap<u32, f32> = cells.iter().copied().collect();
        self.warm.sweep(now, &|c| scores.get(&c).copied(), STALE, SERVED_KEEP);
        let (mut allowed, mut read) = (RATE_BYTES >> self.level.min(2), 0);
        let max = (ENTRY_MAX as usize).min(self.warm.budget() / 4) as u32;
        let mut keys = std::mem::take(&mut self.keys);
        'cells: for &(cell, score) in &cells {
            area.keys_in(cell, &mut keys);
            for &(short, bytes) in &keys {
                if u64::from(bytes) > allowed {
                    break 'cells;
                }
                if bytes > max || self.warm.contains(short) || area.recently_asked(short, super::area::RECENT_KEEP, now) {
                    continue;
                }
                if sig.reads_waiting() {
                    self.pauses[PAUSE_WAITING] += 1;
                    break 'cells;
                }
                let Some(key) = rec.key_of(short) else { continue };
                self.warm.reading(short);
                let got = rec.read(&key);
                self.warm.read_done();
                match got {
                    Ok(parts) => {
                        let entry = WarmEntry::new(key, parts, cell, now);
                        let len = entry.bytes().len() as u64;
                        if !self.warm.insert(short, entry, score) {
                            break 'cells;
                        }
                        allowed = allowed.saturating_sub(len);
                        read += 1;
                    }
                    Err(Unread::Bad) => {
                        self.warm.counts.bad.fetch_add(1, Relaxed);
                    }
                    Err(_) => {}
                }
            }
        }
        self.keys = keys;
        self.cells = cells;
        read
    }

    /// The minute's events (900, 902) and log line, and the turn-down.
    fn minute(&mut self, now: Instant) {
        self.minute_at = Some(now);
        let snap = Snap::of(self.warm);
        let d = snap.minus(&self.was);
        self.was = snap;
        (self.level, self.good) = turn_down(self.level, self.good, d.read_bytes, d.waste_bytes);
        self.emit(&d);
        self.pauses = [0; 5];
        self.ticks = 0;
    }

    fn emit(&self, d: &Snap) {
        let minute = PrefetchMinute {
            level: self.level,
            tier: self.tier,
            amd: cmac_gpu::hwinfo::amd_card(),
            warm_hits: d.warm_hits,
            store_not_warm: d.store_not_warm,
            mib_read: d.read_bytes >> 20,
            mib_waste: d.waste_bytes >> 20,
        };
        let note = format!(
            "early={}; lead_ms_mean={}; late={}; unused={}; used={}; read={}; refused={}; released_mib={}; bad={}",
            d.warm_hits,
            d.lead_ms.checked_div(d.warm_hits).unwrap_or(0),
            d.raced,
            d.unused,
            d.used,
            d.read,
            d.refused,
            d.released_bytes >> 20,
            d.bad
        );
        super::bb::event(PrefetchMinute::KIND, minute.event(), Some(note.clone()));
        let more = PrefetchMore {
            raced: d.raced,
            bad_records: d.bad,
            pauses: self.pauses,
            set_mib: (self.warm.held() >> 20) as u64,
            budget_mib: (self.warm.budget() >> 20) as u64,
            ticks: self.ticks,
        };
        super::bb::event(PrefetchMore::KIND, more.event(), None);
        tracing::info!(
            warm_hits = d.warm_hits,
            store_not_warm = d.store_not_warm,
            mib_read = d.read_bytes >> 20,
            mib_waste = d.waste_bytes >> 20,
            level = self.level,
            pauses = ?self.pauses,
            "loading ahead: the minute ({note})"
        );
    }

    /// The run's end: the last minute, the set emptied, this run in `prefetch.bin`.
    pub(super) fn finish(&mut self, now: Instant) {
        self.minute(now);
        self.warm.release();
        let d = Snap::of(self.warm).minus(&self.began);
        let mib = |b: u64| (b >> 20).min(u64::from(u32::MAX)) as u32;
        let n = |v: u64| v.min(u64::from(u32::MAX)) as u32;
        // (The store's run counts at its first hit or stored entry: read it now, not at start.)
        self.run = (store::snap().run as u32).max(self.run);
        self.history.push(RunFigures {
            run: self.run,
            warm_hits: n(d.warm_hits),
            store_not_warm: n(d.store_not_warm),
            read_mib: mib(d.read_bytes),
            waste_mib: mib(d.waste_bytes),
        });
        let bytes = history_bytes(&self.history);
        let new = self.dir.join(format!("{HISTORY}.new"));
        let written = std::fs::File::create(&new).and_then(|mut f| f.write_all(&bytes)).and_then(|()| std::fs::rename(&new, self.dir.join(HISTORY)));
        if written.is_err() {
            let _ = std::fs::remove_file(&new);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    fn cam(x: f32, y: f32, vx: f32, vy: f32) -> Camera {
        Camera { pos: [x, y], cell: whereabouts::cell_of(x, y), vel: [vx, vy] }
    }

    fn xy(c: u32) -> (i16, i16) {
        whereabouts::cell_xy(c).unwrap()
    }

    fn none(_: u32, out: &mut Vec<(u32, f32)>) {
        out.clear();
    }

    #[test]
    fn the_budget_follows_the_ram_tier() {
        assert_eq!(tier_bytes(Some(63)), 2048 << 20);
        assert_eq!(tier_bytes(Some(31)), 1024 << 20);
        assert_eq!(tier_bytes(Some(23)), 512 << 20);
        assert_eq!(tier_bytes(Some(15)), 0);
        assert_eq!(tier_bytes(None), 0);
        assert_eq!([tier_code(2048 << 20), tier_code(1024 << 20), tier_code(512 << 20), tier_code(0)], [3, 2, 1, 0]);
    }

    #[test]
    fn standing_takes_the_cell_and_its_ring() {
        let mut out = Vec::new();
        choose_cells(cam(10.0, 10.0, 0.0, 0.0), 0, &mut none, &mut out);
        assert_eq!(out.len(), 9);
        assert_eq!(out[0], (whereabouts::cell_at(0, 0), 1.0));
    }

    #[test]
    fn moving_east_takes_the_cells_ahead_and_beside_with_falling_scores() {
        let mut out = Vec::new();
        choose_cells(cam(10.0, 10.0, 20.0, 0.0), 0, &mut none, &mut out);
        let ahead: Vec<_> = out.iter().filter(|(c, _)| xy(*c).1 == 0 && xy(*c).0 > 0).collect();
        // 20 m/s × 3 s = 60 m, at least two cells (128 m): cells 1 and 2 ahead.
        assert_eq!(ahead.iter().map(|(c, _)| xy(*c).0).max(), Some(2));
        assert!(ahead.windows(2).all(|w| w[0].1 >= w[1].1));
        assert!(out.iter().any(|(c, _)| xy(*c) == (1, 1)) && out.iter().any(|(c, _)| xy(*c) == (1, -1)), "one either side");
        assert!(out.iter().all(|(c, _)| xy(*c).0 >= 0), "nothing behind");
    }

    #[test]
    fn negative_coordinates_and_west() {
        let mut out = Vec::new();
        choose_cells(cam(-1.0, -1.0, -20.0, 0.0), 0, &mut none, &mut out);
        assert_eq!(xy(out[0].0), (-1, -1));
        assert!(out.iter().any(|(c, _)| xy(*c) == (-2, -1)) && out.iter().any(|(c, _)| xy(*c) == (-3, -1)));
    }

    #[test]
    fn learned_next_cells_add_to_those_ahead_and_two_hops_only_when_fast() {
        let (a, b, far, small) = (whereabouts::cell_at(1, 0), whereabouts::cell_at(0, 5), whereabouts::cell_at(0, 9), whereabouts::cell_at(9, 9));
        let mut next = |c: u32, out: &mut Vec<(u32, f32)>| {
            out.clear();
            if c == whereabouts::cell_at(0, 0) {
                out.extend([(a, 0.6), (b, 0.3), (small, 0.1)]);
            } else if c == a {
                out.push((far, 1.0));
            }
        };
        let mut out = Vec::new();
        choose_cells(cam(10.0, 10.0, 20.0, 0.0), 0, &mut next, &mut out);
        let score = |c| out.iter().find(|(x, _)| *x == c).map(|s| s.1);

        assert!(score(a).unwrap() > 1.0, "ahead (0.55) and learned (0.48)");
        assert!(score(b).is_some() && score(small).is_none(), "a share under 0.15 is ignored");
        assert!(score(far).is_some(), "two hops above 15 m/s");
        choose_cells(cam(10.0, 10.0, 10.0, 0.0), 0, &mut next, &mut out);
        assert!(out.iter().all(|(c, _)| *c != far), "not at 10 m/s");
    }

    #[test]
    fn at_most_24_cells_deduplicated_and_fewer_when_turned_down() {
        let mut out = Vec::new();
        choose_cells(cam(10.0, 10.0, 140.0, 30.0), 0, &mut none, &mut out);
        assert!(out.len() <= MAX_CELLS);
        let mut ids: Vec<u32> = out.iter().map(|c| c.0).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), out.len());
        choose_cells(cam(10.0, 10.0, 140.0, 30.0), 2, &mut none, &mut out);
        assert!(out.len() <= MAX_CELLS / 4);
    }

    struct Fake {
        short: Cell<bool>,
        waiting: Cell<bool>,
        /// Waiting turns on after this many reads.
        waiting_after: Cell<usize>,
        quiet: Cell<bool>,
        reads: RefCell<Vec<u64>>,
    }

    impl Fake {
        fn new() -> Fake {
            Fake { short: Cell::new(false), waiting: Cell::new(false), waiting_after: Cell::new(usize::MAX), quiet: Cell::new(true), reads: RefCell::new(Vec::new()) }
        }
    }

    impl Signals for Fake {
        fn memory_short(&self) -> bool {
            self.short.get()
        }
        fn reads_waiting(&self) -> bool {
            self.waiting.get() || self.reads.borrow().len() >= self.waiting_after.get()
        }
        fn quiet(&self) -> bool {
            self.quiet.get()
        }
    }

    fn key(short: u64) -> Key {
        let mut b = [0u8; 48];
        b[..8].copy_from_slice(&short.to_le_bytes());
        Key::raw(b)
    }

    impl Records for Fake {
        fn key_of(&self, short: u64) -> Option<Key> {
            (short != 99).then(|| key(short))
        }
        fn read(&self, k: &Key) -> Result<(Vec<u8>, usize), Unread> {
            let short = u64::from_le_bytes(k.bytes()[..8].try_into().unwrap());
            self.reads.borrow_mut().push(short);
            if short == 13 {
                return Err(Unread::Bad);
            }
            Ok((vec![1; 1000], 0))
        }
    }

    /// A map: cell (0, 0) with keys 1..=5, 13 (bad) and 99 (gone from the store); key 4 asked lately.
    struct FakeArea {
        now: Instant,
    }

    impl Area for FakeArea {
        fn keys_in(&mut self, cell: u32, out: &mut Vec<(u64, u32)>) {
            out.clear();
            if cell == whereabouts::cell_at(0, 0) {
                out.extend([(1, 1000), (2, 1000), (99, 1000), (13, 1000), (3, 1000), (4, 1000), (5, 1000)]);
            }
        }
        fn next_cells(&self, _: u32, out: &mut Vec<(u32, f32)>) {
            out.clear();
        }
        fn recently_asked(&self, short: u64, within: Duration, now: Instant) -> bool {
            short == 4 && now.saturating_duration_since(self.now) < within
        }
    }

    fn prefetch() -> Prefetch {
        Prefetch::for_test(Box::leak(Box::new(Warm::new(64 << 20))))
    }

    #[test]
    fn a_tick_reads_the_cells_keys_skipping_warm_recent_gone_and_bad() {
        let (mut p, f, t) = (prefetch(), Fake::new(), Instant::now());
        let mut area = FakeArea { now: t };
        assert_eq!(p.tick(t, Some(cam(1.0, 1.0, 0.0, 0.0)), &f, &mut area, &f), 4);
        assert_eq!(*f.reads.borrow(), [1, 2, 13, 3, 5], "99 is gone from the store, 4 was asked lately");
        assert_eq!(p.warm.counts.bad.load(Relaxed), 1);
        f.reads.borrow_mut().clear();
        assert_eq!(p.tick(t, Some(cam(1.0, 1.0, 0.0, 0.0)), &f, &mut area, &f), 0, "all warm now");
        assert_eq!(*f.reads.borrow(), [13], "only the bad one again");
    }

    #[test]
    fn nothing_is_read_while_a_game_read_waits_and_a_waiting_read_ends_the_tick() {
        let (mut p, f, t) = (prefetch(), Fake::new(), Instant::now());
        let mut area = FakeArea { now: t };
        f.waiting.set(true);
        assert_eq!(p.tick(t, Some(cam(1.0, 1.0, 0.0, 0.0)), &f, &mut area, &f), 0);
        assert!(f.reads.borrow().is_empty());
        assert_eq!(p.pauses[PAUSE_WAITING], 1);
        f.waiting.set(false);
        f.waiting_after.set(2);
        assert_eq!(p.tick(t, Some(cam(1.0, 1.0, 0.0, 0.0)), &f, &mut area, &f), 2, "it stops after the second read");
    }

    #[test]
    fn pauses_without_a_camera_short_memory_or_preparation() {
        let (mut p, f, t) = (prefetch(), Fake::new(), Instant::now());
        let mut area = FakeArea { now: t };
        assert_eq!(p.tick(t, None, &f, &mut area, &f), 0);
        p.tick(t, Some(cam(1.0, 1.0, 0.0, 0.0)), &f, &mut area, &f);
        assert!(p.warm.held() > 0);
        f.short.set(true);
        assert_eq!(p.tick(t, Some(cam(1.0, 1.0, 0.0, 0.0)), &f, &mut area, &f), 0);
        assert_eq!(p.warm.held(), 0, "emptied while memory is short");
        f.short.set(false);
        f.quiet.set(false);
        assert_eq!(p.tick(t, Some(cam(1.0, 1.0, 0.0, 0.0)), &f, &mut area, &f), 0);
        assert_eq!(p.pauses[..4], [1, 1, 0, 1]);
    }

    #[test]
    fn the_rate_cap_bounds_a_tick() {
        let (mut p, f, t) = (prefetch(), Fake::new(), Instant::now());
        struct Big;
        impl Area for Big {
            fn keys_in(&mut self, _: u32, out: &mut Vec<(u64, u32)>) {
                out.clear();
                out.extend((1..100).map(|k| (k, 1 << 20)));
            }
            fn next_cells(&self, _: u32, out: &mut Vec<(u32, f32)>) {
                out.clear();
            }
            fn recently_asked(&self, _: u64, _: Duration, _: Instant) -> bool {
                false
            }
        }
        struct MiB;
        impl Records for MiB {
            fn key_of(&self, short: u64) -> Option<Key> {
                Some(key(short))
            }
            fn read(&self, _: &Key) -> Result<(Vec<u8>, usize), Unread> {
                Ok((vec![0; 1 << 20], 0))
            }
        }
        let read = p.tick(t, Some(cam(1.0, 1.0, 0.0, 0.0)), &f, &mut Big, &MiB);
        assert_eq!(read, (RATE_BYTES >> 20) as usize);
        p.level = 2;
        p.warm.release();
        let read = p.tick(t, Some(cam(1.0, 1.0, 0.0, 0.0)), &f, &mut Big, &MiB);
        assert_eq!(read, (RATE_BYTES >> 22) as usize, "a quarter when turned down twice");
    }

    #[test]
    fn it_turns_down_after_a_wasteful_minute_and_back_after_two_good_ones() {
        const M: u64 = 1 << 20;
        assert_eq!(turn_down(0, 0, 100 * M, 60 * M), (1, 0));
        assert_eq!(turn_down(2, 0, 100 * M, 60 * M), (2, 0));
        assert_eq!(turn_down(0, 0, 10 * M, 9 * M), (0, 0), "too little read to judge, and not good");
        assert_eq!(turn_down(1, 0, 100 * M, 10 * M), (1, 1));
        assert_eq!(turn_down(1, 1, 100 * M, 10 * M), (0, 0));
        assert_eq!(turn_down(1, 1, 100 * M, 40 * M), (1, 0));
    }

    #[test]
    fn the_history_round_trips_keeps_16_and_a_torn_tail_keeps_the_whole_records() {
        let runs: Vec<RunFigures> = (1..=20).map(|r| RunFigures { run: r, warm_hits: r * 10, store_not_warm: 5, read_mib: 7, waste_mib: 1 }).collect();
        let bytes = history_bytes(&runs);
        let back = history_of(&bytes);
        assert_eq!(back.len(), 16);
        assert_eq!(back[0].run, 5);
        assert_eq!(back.last(), runs.last());
        assert_eq!(history_of(&bytes[..bytes.len() - 3]).len(), 15);
        let mut bad = bytes.clone();
        bad[24 + 2 * HISTORY_REC] ^= 1;
        assert_eq!(history_of(&bad).len(), 2);
        assert!(history_of(b"junk").is_empty());
        assert_eq!(RunFigures { warm_hits: 3, store_not_warm: 1, ..Default::default() }.permille(), 750);
    }
}
