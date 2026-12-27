//! The black box (2026-12-18): an always-on recorder of one counter record a
//! frame and typed events, kept in bounded in-memory rings and written by one
//! background thread (`mud-bb`) to compressed session files, one chunk per
//! second, with nothing dropped by rate limits. No D3D here: the GPU crate
//! fills the records, the report and detectors read the files
//! (`docs/blackbox.md`).
//!
//! Producers (any thread; each call is a few atomic stores, no lock, no
//! allocation, and a no-op until [`start`]):
//!
//! ```no_run
//! use mudskipper_blackbox::{self as bb, Col, EventKind, FrameRec};
//! let mut f = FrameRec::ZERO;
//! f.set(Col::Frame, 1234);
//! f.set(Col::FrameUs, 16_400);
//! bb::frame(&f);
//! let id = bb::event(EventKind::Reupload, [17, 0x7ff6_1234_0000, 1 << 20, 0]);
//! // a text log line can then say `bb_event={}` with id.0
//! ```

pub mod case;
pub mod detect;
pub mod import;
pub mod payload;
pub mod read;
pub mod report;
pub mod ring;
pub mod schema;
// The per-slot texture events, coalesced (2026-12-18).
pub mod slots;
// Lane r-tools (2026-12-22): the payloads of events 625-631 (build stamp, RT
// picture state, texture detail, mip hand-outs).
pub mod stamps;
pub mod store;
pub mod upgrade;

pub use read::Session;
pub use schema::{
    AMD_PROMOTE_PAST, AMD_PROMOTE_TOLD, AUX_FRAMES, AUX_NOTE, AUX_SWITCH, COLS, COUNTERS, Col, CounterDef, EventId, EventKind, EventRec, FrameRec, Kind,
    PIPELINE_GUARD_CRASHED, PIPELINE_GUARD_DROPPED, PIPELINE_GUARD_HUNG, PIPELINE_GUARD_SKIPPED, PIPELINE_GUARD_SKIPPED_ANY, SCHEMA_VERSION, StrId,
    Unit, flags, pack_fmt_w_h, unpack_fmt_w_h,
};
pub use store::Stats;

use ring::{Cursor, Ring};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

/// Words of an event in its ring (the id is the ring index + 1).
const EVENT_WORDS: usize = 7;

/// Longest interned string kept (bytes; longer ones are cut).
pub const MAX_STRING_LEN: usize = 512;
/// Longest note kept (bytes; longer ones are cut).
pub const MAX_NOTE_LEN: usize = 4096;
/// Most strings interned in a session.
pub const MAX_STRINGS: usize = 1 << 16;
/// Between the phase and the kind of work in a `phase_program` event's text (2026-12-23).
pub const PHASE_PROGRAM_SEP: &str = " | ";

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn cut(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// The OS id of this thread (cached), and whether this is its first event.
fn thread_id() -> (u32, bool) {
    thread_local! {
        static TID: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    }
    TID.with(|t| {
        if t.get() != 0 {
            return (t.get(), false);
        }
        #[cfg(windows)]
        // SAFETY: no arguments, no preconditions.
        let id = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
        #[cfg(not(windows))]
        let id = {
            static NEXT: AtomicU32 = AtomicU32::new(1);
            NEXT.fetch_add(1, Ordering::Relaxed)
        };
        let id = id.max(1);
        t.set(id);
        (id, true)
    })
}

#[derive(Default)]
struct Strings {
    map: HashMap<Arc<str>, u32>,
    /// Id `i + 1` is `list[i]`.
    list: Vec<Arc<str>>,
    bytes: usize,
    cap_bytes: usize,
    dropped: u64,
}

#[derive(Default)]
struct Notes {
    /// (sequence, event id, text), oldest first.
    q: VecDeque<(u64, u64, Arc<str>)>,
    bytes: usize,
    cap_bytes: usize,
    next_seq: u64,
    /// Every note with a lower sequence was handed to the writer.
    written_seq: u64,
    lost: u64,
}

#[derive(Default)]
struct Meta {
    current: BTreeMap<String, String>,
    pending: Vec<(u64, String, String)>,
}

/// The recorder: rings, string table, notes and meta. One lives behind the
/// global API ([`start`]); tests and tools may make their own.
pub struct Recorder {
    start: Instant,
    frames: Ring<COLS>,
    events: Ring<EVENT_WORDS>,
    strings: Mutex<Strings>,
    notes: Mutex<Notes>,
    meta: Mutex<Meta>,
    current_frame: AtomicU32,
    events_at_last_frame: AtomicU64,
    /// Flags OR-ed into the next frame record (a mark sets [`flags::MARK`]).
    pending_flags: AtomicU64,
    marks: AtomicU64,
    stats: Mutex<Stats>,
    last_error: Mutex<Option<String>>,
}

impl Recorder {
    /// A recorder whose rings, notes and strings take about `budget_bytes`:
    /// frames 1/4, events 1/2, notes 1/8, strings 1/8.
    pub fn new(budget_bytes: usize) -> Recorder {
        Recorder {
            start: Instant::now(),
            frames: Ring::for_bytes(budget_bytes / 4),
            events: Ring::for_bytes(budget_bytes / 2),
            strings: Mutex::new(Strings { cap_bytes: budget_bytes / 8, ..Strings::default() }),
            notes: Mutex::new(Notes { cap_bytes: budget_bytes / 8, ..Notes::default() }),
            meta: Mutex::new(Meta::default()),
            current_frame: AtomicU32::new(0),
            events_at_last_frame: AtomicU64::new(0),
            pending_flags: AtomicU64::new(0),
            marks: AtomicU64::new(0),
            stats: Mutex::new(Stats::default()),
            last_error: Mutex::new(None),
        }
    }

    /// Microseconds since this recorder began.
    #[inline]
    pub fn now_us(&self) -> u64 {
        self.start.elapsed().as_micros() as u64
    }

    /// The frame records' and events' ring capacities (records).
    pub fn capacities(&self) -> (u64, u64) {
        (self.frames.capacity(), self.events.capacity())
    }

    pub fn current_frame(&self) -> u32 {
        self.current_frame.load(Ordering::Relaxed)
    }

    /// Records a frame. [`Col::TimeUs`] is filled if 0, [`Col::Events`] always,
    /// pending flags OR-ed into [`Col::Flags`].
    pub fn frame(&self, rec: &FrameRec) {
        let mut v = rec.v;
        if v[Col::TimeUs as usize] == 0 {
            v[Col::TimeUs as usize] = self.now_us();
        }
        let head = self.events.head();
        let before = self.events_at_last_frame.swap(head, Ordering::Relaxed);
        v[Col::Events as usize] = head.saturating_sub(before);
        v[Col::Flags as usize] |= self.pending_flags.swap(0, Ordering::Relaxed);
        self.current_frame.store(v[Col::Frame as usize] as u32, Ordering::Relaxed);
        self.frames.push(&v);
    }

    /// Records an event of any code (the general form of [`event`]).
    pub fn event_raw(&self, kind: u16, aux: u16, text: StrId, p: [u64; 4], note: Option<&str>) -> EventId {
        let (thread, first) = thread_id();
        if first {
            let name = std::thread::current().name().unwrap_or("?").to_owned();
            self.set_meta(&format!("thread.{thread}"), &name);
        }
        let aux = (aux & !AUX_NOTE) | if note.is_some() { AUX_NOTE } else { 0 };
        let rec = EventRec {
            id: 0,
            us: self.now_us(),
            frame: self.current_frame(),
            kind,
            aux,
            text: text.0,
            thread,
            p,
        };
        let id = self.events.push(&rec.ring_words()) + 1;
        if let Some(n) = note {
            self.push_note(id, n);
        }
        EventId(id)
    }

    fn push_note(&self, id: u64, text: &str) {
        let text: Arc<str> = Arc::from(cut(text, MAX_NOTE_LEN));
        let mut n = lock(&self.notes);
        let seq = n.next_seq;
        n.next_seq += 1;
        n.bytes += text.len();
        n.q.push_back((seq, id, text));
        while n.bytes > n.cap_bytes && n.q.len() > 1 {
            let (seq, _, t) = n.q.pop_front().unwrap();
            n.bytes -= t.len();
            if seq >= n.written_seq {
                n.lost += 1;
            }
        }
    }

    /// The id of `s` in this session's string table (the same id for the
    /// same text). Takes a lock: hot callers intern once and keep the id.
    pub fn intern(&self, s: &str) -> StrId {
        let s = cut(s, MAX_STRING_LEN);
        let mut t = lock(&self.strings);
        if let Some(id) = t.map.get(s) {
            return StrId(*id);
        }
        if t.list.len() >= MAX_STRINGS || t.bytes + s.len() > t.cap_bytes {
            t.dropped += 1;
            return StrId::OVERFLOW;
        }
        let a: Arc<str> = Arc::from(s);
        t.list.push(a.clone());
        let id = t.list.len() as u32;
        t.bytes += s.len();
        t.map.insert(a, id);
        StrId(id)
    }

    /// A fact about the session (`card`, `driver`, `setting.X`, `thread.<id>`):
    /// written at once, and in every later part's header.
    pub fn set_meta(&self, key: &str, value: &str) {
        let us = self.now_us();
        let mut m = lock(&self.meta);
        m.current.insert(key.to_owned(), value.to_owned());
        m.pending.push((us, key.to_owned(), value.to_owned()));
    }

    /// A mark: a [`EventKind::Mark`] event with `label` as its note,
    /// numbered 1, 2 …; the next frame record carries [`flags::MARK`].
    pub fn mark(&self, label: &str, source: u64) -> EventId {
        let n = self.marks.fetch_add(1, Ordering::Relaxed) + 1;
        self.pending_flags.fetch_or(flags::MARK, Ordering::Relaxed);
        self.event_raw(EventKind::Mark as u16, 0, StrId::NONE, [n, source, 0, 0], Some(label))
    }

    /// A copy of everything held in memory now, without stopping producers.
    pub fn snapshot(&self) -> Snapshot {
        let frames = self.frames.snapshot().into_iter().map(|(_, w)| FrameRec { v: w }).collect();
        let events = self.events.snapshot().iter().map(|(i, w)| EventRec::from_words(i + 1, w)).collect();
        let notes = lock(&self.notes).q.iter().map(|(_, id, t)| (*id, t.clone())).collect();
        let strings = lock(&self.strings).list.clone();
        Snapshot { taken_us: self.now_us(), frames, events, notes, strings }
    }

    pub fn stats(&self) -> Stats {
        *lock(&self.stats)
    }

    /// The last error writing the session file, if any.
    pub fn last_error(&self) -> Option<String> {
        lock(&self.last_error).clone()
    }
}

/// A copy of the rings at one moment ([`snapshot`]): for case dumps and
/// online detectors.
#[derive(Debug, Default)]
pub struct Snapshot {
    pub taken_us: u64,
    /// Oldest first.
    pub frames: Vec<FrameRec>,
    /// In id order.
    pub events: Vec<EventRec>,
    /// (event id, note).
    pub notes: Vec<(u64, Arc<str>)>,
    /// The string table (id `i + 1` is `strings[i]`).
    pub strings: Vec<Arc<str>>,
}

impl Snapshot {
    pub fn string(&self, id: StrId) -> Option<&str> {
        self.strings.get((id.0 as usize).checked_sub(1)?).map(|s| &**s)
    }

    pub fn note(&self, event_id: u64) -> Option<&str> {
        self.notes.iter().rev().find(|n| n.0 == event_id).map(|n| &*n.1)
    }

    pub fn frames_between(&self, from_us: u64, to_us: u64) -> impl Iterator<Item = &FrameRec> {
        self.frames.iter().filter(move |f| (from_us..to_us).contains(&f.time_us()))
    }

    pub fn events_between(&self, from_us: u64, to_us: u64) -> impl Iterator<Item = &EventRec> {
        self.events.iter().filter(move |e| (from_us..to_us).contains(&e.us))
    }
}

/// What the `mud-bb` thread drained in one tick, handed to [`on_tick`] hooks
/// (the online detectors) after it is written.
pub struct Tick<'a> {
    pub now_us: u64,
    pub frames: &'a [FrameRec],
    pub events: &'a [EventRec],
    pub recorder: &'a Recorder,
}

/// A hook run by the `mud-bb` thread after every tick.
pub type TickHook = Box<dyn FnMut(&Tick<'_>) + Send>;

/// How the black box runs ([`Config::from_env`] for the game).
#[derive(Clone, Debug)]
pub struct Config {
    /// `MUD_BB` (on unless `0`, `off` or `false`).
    pub enabled: bool,
    /// Where session files go ([`store::default_dir`]).
    pub dir: PathBuf,
    /// Memory for rings, notes and strings: `MUD_BB_MB` (48 by default).
    pub ring_bytes: usize,
    /// The folder's `.bb` files are kept under this: `MUD_BB_DISK_MB` (1024 by default).
    pub disk_bytes: u64,
    /// A session file is closed and the next part begun past this (1/8 of
    /// `disk_bytes`, 1 to 128 MB).
    pub part_bytes: u64,
    /// The build, for the header.
    pub build: String,
    /// Switches set for the run (name, value).
    pub switches: Vec<(String, String)>,
    /// The PC (key, value); the GPU crate adds the card.
    pub pc: Vec<(String, String)>,
    /// How often the writer drains and writes (1 s).
    pub tick: Duration,
    /// `MUD_BB_SYNC` (on unless `0`, `off`, `false` or `no`; rewrite step
    /// A5, 2026-12-19): after each write the `mud-bb` thread has the system
    /// put the file on the disk itself ([`store::SessionWriter::sync`]), so a
    /// PC freeze loses at most the last second. Off: written to the
    /// system's cache only, as before (a kill keeps it, a freeze may not).
    pub sync: bool,
}

impl Config {
    /// The defaults, reading no environment.
    pub fn new(build: &str) -> Config {
        let disk_bytes = 1024 << 20;
        Config {
            enabled: true,
            dir: store::default_dir(),
            ring_bytes: 64 << 20,
            disk_bytes,
            part_bytes: Self::part_for(disk_bytes),
            build: build.to_owned(),
            switches: Vec::new(),
            pc: Vec::new(),
            tick: Duration::from_secs(1),
            sync: true,
        }
    }

    fn part_for(disk_bytes: u64) -> u64 {
        (disk_bytes / 8).clamp(1 << 20, 128 << 20)
    }

    /// The defaults with `MUD_BB`, `MUD_BB_MB` (4 to 1024) and
    /// `MUD_BB_DISK_MB` (16 to 65536); every `MUD_*`/`CMAC_*` variable set
    /// goes in [`Config::switches`], the CPU in [`Config::pc`].
    pub fn from_env(build: &str) -> Config {
        let mut c = Config::new(build);
        let var = |n: &str| std::env::var(n).ok().map(|v| v.trim().to_owned());
        if let Some(v) = var("MUD_BB") {
            c.enabled = !matches!(v.to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no");
        }
        if let Some(v) = var("MUD_BB_SYNC") {
            c.sync = !matches!(v.to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no");
        }
        if let Some(mb) = var("MUD_BB_MB").and_then(|v| v.parse::<usize>().ok()) {
            c.ring_bytes = mb.clamp(4, 1024) << 20;
        }
        if let Some(mb) = var("MUD_BB_DISK_MB").and_then(|v| v.parse::<u64>().ok()) {
            c.disk_bytes = mb.clamp(16, 65536) << 20;
            c.part_bytes = Self::part_for(c.disk_bytes);
        }
        let mut sw: Vec<(String, String)> = std::env::vars()
            .filter(|(k, _)| k.starts_with("MUD_") || k.starts_with("CMAC_"))
            .collect();
        sw.sort();
        c.switches = sw;
        if let Ok(n) = std::thread::available_parallelism() {
            c.pc.push(("cpu_threads".into(), n.get().to_string()));
        }
        if let Some(cpu) = var("PROCESSOR_IDENTIFIER") {
            c.pc.push(("cpu".into(), cpu));
        }
        c
    }
}

/// The writer side: drains a recorder into session files, rotating parts.
/// The `mud-bb` thread runs one; tests drive it by hand.
pub struct Pump {
    rec: Arc<Recorder>,
    cfg: Config,
    session: String,
    started_unix_ms: u64,
    part: u32,
    writer: Option<store::SessionWriter>,
    frame_cur: Cursor,
    event_cur: Cursor,
    strings_written: usize,
    stats: Stats,
    stats_written: Option<Stats>,
    bytes_before_part: u64,
    frames_buf: Vec<(u64, [u64; COLS])>,
    events_buf: Vec<(u64, [u64; EVENT_WORDS])>,
}

impl Pump {
    /// Makes the session's first file in `cfg.dir` (after trimming the folder
    /// to `cfg.disk_bytes`).
    pub fn create(rec: Arc<Recorder>, cfg: Config) -> io::Result<Pump> {
        std::fs::create_dir_all(&cfg.dir)?;
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default();
        let session = store::new_session_name(&cfg.dir, now.as_secs());
        let mut p = Pump {
            rec,
            cfg,
            session,
            started_unix_ms: now.as_millis() as u64,
            part: 0,
            writer: None,
            frame_cur: Cursor::default(),
            event_cur: Cursor::default(),
            strings_written: 0,
            stats: Stats::default(),
            stats_written: None,
            bytes_before_part: 0,
            frames_buf: Vec::new(),
            events_buf: Vec::new(),
        };
        p.stats.files_deleted += store::enforce_disk_cap(&p.cfg.dir, p.cfg.disk_bytes, None).unwrap_or(0);
        p.open_part()?;
        Ok(p)
    }

    /// The file being written.
    pub fn path(&self) -> PathBuf {
        self.cfg.dir.join(store::part_file_name(&self.session, self.part))
    }

    pub fn session_name(&self) -> &str {
        &self.session
    }

    fn open_part(&mut self) -> io::Result<()> {
        let mut h = store::Header::new(&self.cfg.build, &self.session, self.part, self.started_unix_ms);
        h.switches = self.cfg.switches.clone();
        h.pc = self.cfg.pc.clone();
        h.meta = lock(&self.rec.meta).current.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        let w = store::SessionWriter::create(&self.path(), &h)?;
        self.writer = Some(w);
        self.strings_written = 0;
        self.stats.parts += 1;
        Ok(())
    }

    fn rotate(&mut self) -> io::Result<()> {
        if let Some(mut w) = self.writer.take() {
            // (A closed part goes to the disk itself too, when asked.)
            if self.cfg.sync { w.sync()? } else { w.flush()? }
            self.bytes_before_part += w.bytes();
        }
        self.part += 1;
        self.open_part()?;
        let keep = self.path();
        self.stats.files_deleted +=
            store::enforce_disk_cap(&self.cfg.dir, self.cfg.disk_bytes, Some(&keep)).unwrap_or(0);
        Ok(())
    }

    /// Drains the rings, writes what is new, runs `hooks`.
    pub fn tick(&mut self, hooks: &mut [TickHook]) -> io::Result<()> {
        self.frames_buf.clear();
        self.events_buf.clear();
        self.frame_cur.drain(&self.rec.frames, &mut self.frames_buf);
        self.event_cur.drain(&self.rec.events, &mut self.events_buf);
        let frames: Vec<FrameRec> = self.frames_buf.iter().map(|(_, w)| FrameRec { v: *w }).collect();
        let events: Vec<EventRec> =
            self.events_buf.iter().map(|(i, w)| EventRec::from_words(i + 1, w)).collect();
        let result = self.write(&frames, &events);
        if let Err(e) = &result {
            *lock(&self.rec.last_error) = Some(e.to_string());
        }
        let tick = Tick { now_us: self.rec.now_us(), frames: &frames, events: &events, recorder: &self.rec };
        for h in hooks.iter_mut() {
            h(&tick);
        }
        result
    }

    /// After [`tick`](Self::tick), with no lock held that any recording
    /// thread takes: puts what was written on the disk itself
    /// ([`Config::sync`]), timed into [`Stats::syncs`],
    /// [`Stats::sync_max_us`] and [`Stats::syncs_slow`] (written with the
    /// next tick's stats). Nothing when the switch is off.
    pub fn sync(&mut self) -> io::Result<()> {
        if !self.cfg.sync {
            return Ok(());
        }
        let Some(w) = self.writer.as_mut() else { return Ok(()) };
        let t = Instant::now();
        let result = w.sync();
        let us = t.elapsed().as_micros() as u64;
        self.stats.syncs += 1;
        self.stats.sync_max_us = self.stats.sync_max_us.max(us);
        if us >= store::SLOW_SYNC_US {
            self.stats.syncs_slow += 1;
        }
        *lock(&self.rec.stats) = self.stats;
        if let Err(e) = &result {
            *lock(&self.rec.last_error) = Some(e.to_string());
        }
        result
    }

    fn write(&mut self, frames: &[FrameRec], events: &[EventRec]) -> io::Result<()> {
        if self.writer.as_ref().is_some_and(|w| w.bytes() >= self.cfg.part_bytes) {
            self.rotate()?;
        }
        if self.writer.is_none() {
            self.open_part()?;
        }
        let strings: Vec<Arc<str>> = {
            let t = lock(&self.rec.strings);
            self.stats.strings_dropped = t.dropped;
            t.list[self.strings_written..].to_vec()
        };
        let notes: Vec<(u64, Arc<str>)> = {
            let mut n = lock(&self.rec.notes);
            let from = n.written_seq;
            let out = n.q.iter().filter(|q| q.0 >= from).map(|q| (q.1, q.2.clone())).collect();
            n.written_seq = n.next_seq;
            self.stats.notes_lost = n.lost;
            out
        };
        let meta = std::mem::take(&mut lock(&self.rec.meta).pending);
        self.stats.frames += frames.len() as u64;
        self.stats.events += events.len() as u64;
        self.stats.frames_lost = self.frame_cur.lost;
        self.stats.events_lost = self.event_cur.lost;

        let w = self.writer.as_mut().expect("a part is open");
        let first = self.strings_written as u32 + 1;
        w.write_strings(strings.iter().enumerate().map(|(i, s)| (first + i as u32, &**s)))?;
        self.strings_written += strings.len();
        w.write_frames(frames)?;
        w.write_events(events)?;
        w.write_notes(notes.iter().map(|(id, t)| (*id, &**t)))?;
        w.write_meta(meta.iter().map(|(us, k, v)| (*us, k.as_str(), v.as_str())))?;
        self.stats.bytes_written = self.bytes_before_part + w.bytes();
        // Stats only when something besides the byte count changed.
        let mut cmp = self.stats;
        cmp.bytes_written = 0;
        if self.stats_written.is_none_or(|s| s != cmp) {
            w.write_stats(&self.stats)?;
            self.stats_written = Some(cmp);
            self.stats.bytes_written = self.bytes_before_part + w.bytes();
        }
        w.flush()?;
        *lock(&self.rec.stats) = self.stats;
        Ok(())
    }
}

// ---- the global black box ----

struct Ctl {
    stop: AtomicBool,
    flush_req: AtomicU64,
    flush_done: Mutex<u64>,
    cv: Condvar,
}

struct Global {
    rec: Arc<Recorder>,
    path: PathBuf,
    session: String,
    ctl: Arc<Ctl>,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
    hooks: Arc<Mutex<Vec<TickHook>>>,
}

static GLOBAL: OnceLock<Global> = OnceLock::new();
static START: Mutex<()> = Mutex::new(());

#[inline]
fn rec() -> Option<&'static Recorder> {
    GLOBAL.get().map(|g| &*g.rec)
}

/// Starts the black box: the recorder, the session's first file and the
/// `mud-bb` thread. Gives the file's path; `None` if `cfg.enabled` is off.
/// A second call gives the running session's path and changes nothing.
pub fn start(cfg: Config) -> io::Result<Option<PathBuf>> {
    let _g = lock(&START);
    if let Some(g) = GLOBAL.get() {
        return Ok(Some(g.path.clone()));
    }
    if !cfg.enabled {
        return Ok(None);
    }
    let rec = Arc::new(Recorder::new(cfg.ring_bytes));
    rec.set_meta("bb.ring_mb", &(cfg.ring_bytes >> 20).to_string());
    let tick = cfg.tick;
    let mut pump = Pump::create(rec.clone(), cfg)?;
    let path = pump.path();
    let session = pump.session_name().to_owned();
    let ctl = Arc::new(Ctl {
        stop: AtomicBool::new(false),
        flush_req: AtomicU64::new(0),
        flush_done: Mutex::new(0),
        cv: Condvar::new(),
    });
    let hooks: Arc<Mutex<Vec<TickHook>>> = Arc::default();
    let (c, h) = (ctl.clone(), hooks.clone());
    let thread = std::thread::Builder::new().name("mud-bb".into()).spawn(move || {
        loop {
            std::thread::park_timeout(tick);
            let req = c.flush_req.load(Ordering::Acquire);
            let stopping = c.stop.load(Ordering::Acquire);
            let _ = pump.tick(&mut lock(&h));
            // (The hooks' lock is let go above: the sync holds none.)
            let _ = pump.sync();
            let mut done = lock(&c.flush_done);
            *done = (*done).max(req);
            c.cv.notify_all();
            drop(done);
            if stopping {
                break;
            }
        }
    })?;
    let _ = GLOBAL.set(Global { rec, path: path.clone(), session, ctl, thread: Mutex::new(Some(thread)), hooks });
    Ok(Some(path))
}

/// Writes what is left and stops the `mud-bb` thread (at exit). Records
/// pushed afterwards stay in memory only.
pub fn stop() {
    let Some(g) = GLOBAL.get() else { return };
    let Some(t) = lock(&g.thread).take() else { return };
    // (The last second's slot tally, before the final write.)
    slots::flush_global();
    g.ctl.stop.store(true, Ordering::Release);
    t.thread().unpark();
    let _ = t.join();
}

/// Has the writer write everything recorded so far now (before a crash
/// report, a case dump); waits up to 2 s.
pub fn flush() {
    let Some(g) = GLOBAL.get() else { return };
    let guard = lock(&g.thread);
    let Some(t) = guard.as_ref() else { return };
    let want = g.ctl.flush_req.fetch_add(1, Ordering::AcqRel) + 1;
    t.thread().unpark();
    drop(guard);
    let done = lock(&g.ctl.flush_done);
    let _ = g.ctl.cv.wait_timeout_while(done, Duration::from_secs(2), |d| *d < want);
}

/// Whether [`start`] ran (and the black box records).
#[inline]
pub fn running() -> bool {
    GLOBAL.get().is_some()
}

/// The running session's first file.
pub fn session_path() -> Option<&'static Path> {
    GLOBAL.get().map(|g| g.path.as_path())
}

/// The running session's name (`session-<unix seconds>`).
pub fn session_name() -> Option<&'static str> {
    GLOBAL.get().map(|g| g.session.as_str())
}

/// Microseconds since the session started (0 before).
#[inline]
pub fn now_us() -> u64 {
    rec().map_or(0, Recorder::now_us)
}

/// The frame being made (the last [`frame`]'s number).
pub fn current_frame() -> u32 {
    rec().map_or(0, Recorder::current_frame)
}

/// Records a frame's counters (once a frame, from the present path).
#[inline]
pub fn frame(rec_: &FrameRec) {
    if let Some(r) = rec() {
        r.frame(rec_);
    }
}

/// Records an event; payload words as [`EventKind::fields`] names them.
#[inline]
pub fn event(kind: EventKind, p: [u64; 4]) -> EventId {
    rec().map_or(EventId(0), |r| r.event_raw(kind as u16, 0, StrId::NONE, p, None))
}

/// An event with its small extra value ([`EventRec::aux`], 15 bits) and an
/// interned string.
#[inline]
pub fn event_with(kind: EventKind, aux: u16, text: StrId, p: [u64; 4]) -> EventId {
    rec().map_or(EventId(0), |r| r.event_raw(kind as u16, aux, text, p, None))
}

/// An event with a free-text note (kept apart, 4 KB at most; takes a short
/// lock and allocates: not for per-draw use).
pub fn event_note(kind: EventKind, text: StrId, p: [u64; 4], note: &str) -> EventId {
    rec().map_or(EventId(0), |r| r.event_raw(kind as u16, 0, text, p, Some(note)))
}

/// An event of any code (experiments use codes 1000 and above).
pub fn event_raw(kind: u16, aux: u16, text: StrId, p: [u64; 4], note: Option<&str>) -> EventId {
    rec().map_or(EventId(0), |r| r.event_raw(kind, aux, text, p, note))
}

/// A mark (F4, a hotkey, a script): numbered, labelled, flags the next frame.
/// `source`: the producer's code (0 = unspecified).
pub fn mark(label: &str, source: u64) -> EventId {
    rec().map_or(EventId(0), |r| r.mark(label, source))
}

/// A setting changed while running: a [`EventKind::Setting`] event (name
/// interned, value as note) and the meta `setting.<name>`.
pub fn setting(name: &str, value: &str) -> EventId {
    let Some(r) = rec() else { return EventId(0) };
    r.set_meta(&format!("setting.{name}"), value);
    let id = r.intern(name);
    r.event_raw(EventKind::Setting as u16, 0, id, [0; 4], Some(value))
}

/// Whether an on/off switch's text says off (plan G1, 2026-12-19): empty,
/// `0`, `off`, `false` or `no`, spaces around it and letter case ignored.
/// The engine's on/off switches (the GPU crate's `switch`) and the
/// detectors read a switch's value through this, so `MUD_X=off` is off
/// everywhere (before, many readers took any value but `0` as on).
pub fn says_off(value: &str) -> bool {
    let v = value.trim();
    ["", "0", "off", "false", "no"].iter().any(|w| v.eq_ignore_ascii_case(w))
}

/// A log line (the tracing layer's WARN/ERROR): `level` 1 error … 5 trace,
/// `shape` a hash of the line's fixed text, the target interned, the message
/// as note.
pub fn log_event(level: u8, target: &str, shape: u64, message: &str) -> EventId {
    let Some(r) = rec() else { return EventId(0) };
    let t = r.intern(target);
    r.event_raw(EventKind::LogEvent as u16, 0, t, [level as u64, shape, 0, 0], Some(message))
}

/// A string's id in the session's table ([`StrId::NONE`] before [`start`]).
pub fn intern(s: &str) -> StrId {
    rec().map_or(StrId::NONE, |r| r.intern(s))
}

/// Sets a fact about the session ([`Recorder::set_meta`]).
pub fn set_meta(key: &str, value: &str) {
    if let Some(r) = rec() {
        r.set_meta(key, value);
    }
}

/// A copy of the rings now, for a case dump ([`Recorder::snapshot`]).
pub fn snapshot() -> Option<Arc<Snapshot>> {
    rec().map(|r| Arc::new(r.snapshot()))
}

/// The writer's counts so far.
pub fn stats() -> Option<Stats> {
    rec().map(Recorder::stats)
}

/// The last error writing the session file.
pub fn last_error() -> Option<String> {
    rec().and_then(Recorder::last_error)
}

/// Runs `hook` on the `mud-bb` thread after every tick (online detectors).
pub fn on_tick(hook: TickHook) {
    if let Some(g) = GLOBAL.get() {
        lock(&g.hooks).push(hook);
    }
}

/// The running recorder itself.
pub fn recorder() -> Option<&'static Recorder> {
    rec()
}

#[cfg(test)]
mod tests;
