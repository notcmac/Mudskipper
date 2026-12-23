//! The learning library (the learning plan's A1, 2026-12-23): the decoded-result store
//! ([`super`]) learns which entries each run uses, keeps its size under the player's cap by
//! dropping the coldest entries, and gives their disk space back.
//!
//! - **What it learns:** `use.bin` beside `index.bin`, one 16-byte record per index slot (the
//!   index record's number): the last run the entry was used in, how many runs used it, the
//!   area map's cells (A3's) and flags. A run counter in its header counts a run only at its
//!   first hit or first stored entry, so a preparation run or a start that never streams does
//!   not age the library. It is advisory: a wrong or lost `use.bin` can only make a worse
//!   choice of what to drop, never serve a wrong byte (every hit is still checked by key,
//!   path and CRC).
//! - **Dropping:** the cap counts live bytes. Past it (or short of the drive's reserve), the
//!   writer drops entries down to 90% of the cap: unused for the most runs, then used in the
//!   fewest, then the oldest record, then by key. An entry used or stored in this run is never
//!   dropped. A dropped entry gets a tombstone index record (offset `u64::MAX`), which an older
//!   engine reads as bad and skips.
//! - **Giving the space back:** `data.bin` is made a sparse file at its first punch (a sparse
//!   file's cached reads cost more, so not before; review of waves 0-2) and the dead records'
//!   whole 64 KiB blocks are freed in place (`FSCTL_SET_ZERO_DATA`); no byte moves. Rarely (a drive without
//!   sparse files, much dead space, or an index mostly of dead records), a copy on a thread in
//!   background mode (low CPU and drive priority, [`lower_this_thread`])
//!   writes the live records, each checked, to `*.next.bin` and a journal; the next start puts
//!   them in place by a roll-forward that is safe to kill at any step ([`recover`]); its
//!   renames go through `MoveFileExW` with write-through ([`rename_durable`]).
//! - **For the launcher:** `<cache>\learning.txt`, counts only, written once a minute and at
//!   the end of a run (other parts add their lines through [`add_status_hook`]); and the
//!   launcher's reset marker `<cache>\learning-reset.txt`, read and removed at the start
//!   (event 905, with the reset's age in days from the marker's time).
//! - **Black box:** 898 through `dstorage::bb::minute`, 901 `library_upkeep` for each upkeep
//!   action (its note: `sparse=` with an eviction, `priority=` and `journal_write_through=`
//!   with a compaction) and 905 `learning_reset` (`super::super::bb`). Counts only: no key, path, position
//!   or file name.
//!
//! With the library off nothing here runs: no `use.bin`, no tombstone, no sparse flag, no
//! thread, no timeout on the writer's wait, no event (only [`recover`] reads a journal an
//! earlier library run left, so that the files stay whole).

use std::collections::HashSet;
use std::fs::{File, OpenOptions};
use std::hash::BuildHasherDefault;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Acquire, Ordering::Relaxed, Ordering::Release};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use mudskipper_blackbox::payload::learning::{LearningReset, LibraryUpkeep, RESET_LIBRARY, RESET_TUNING};

use super::{
    ENTRIES, Entry, FILE_SHARE_READ, FILE_SHARE_WRITE, Files, HEADER, INDEX_RECORD, IndexMap, KEEP_FREE,
    Key, KeyHasher, Loc, PENDING, RECORD_HEAD, Room, STORE, Store, WRITE_GROUP_BYTES, ZLIB_BYTES, file_header,
    index_record, parse_index_record, read_all_at, record_checks, write_all_at,
};

/// A tombstone index record's offset: the key was dropped.
pub(super) const TOMBSTONE: u64 = u64::MAX;
/// The cap's default with the library on (`CMAC_DSTORAGE_CACHE_GB` overrides it).
pub(super) const DEFAULT_CAP_GB: u64 = 40;
/// How long the writer waits for work before its upkeep (with the library on only).
pub(super) const TICK: Duration = Duration::from_secs(10);
const MINUTE: Duration = Duration::from_secs(60);

const USE_FILE: &str = "use.bin";
const USE_MAGIC: &[u8; 16] = b"cmac dstor use\0\0";
const USE_HEADER: u64 = 64;
const USE_RECORD: usize = 16;
/// `use.bin` records written a page at a time (4 KiB).
const USE_PAGE: usize = 256;
const USE_ZLIB: u8 = 1;
const USE_DEAD: u8 = 2;
/// A4's: the entry was read ahead (bit 2); kept here so the flags stay one table.
#[allow(dead_code)] // (Not set in v1: A4 counts its hits through `store::note_used`, events 900/902.)
const USE_PREFETCHED: u8 = 4;

/// The use cells come in chunks that never move, so a hit reads them without a lock.
const CHUNK: usize = 4096;
/// At most 2^24 index slots are learned (73,553 entries in a full store today); a slot past
/// them reads as neutral.
const MAX_CHUNKS: usize = 4096;

/// Space is given back in whole blocks of this size (safe for NTFS sparse allocation on 4 KiB
/// clusters).
const PUNCH_UNIT: u64 = 64 << 10;
/// Keys dropped this run, remembered to count entries dropped and stored again (thrash).
const EVICTED_REMEMBERED: usize = 1 << 16;

const DATA_NEXT: &str = "data.next.bin";
const INDEX_NEXT: &str = "index.next.bin";
const USE_NEXT: &str = "use.next.bin";
const JOURNAL: &str = "compact.journal";
const JOURNAL_TMP: &str = "compact.journal.tmp";
const JOURNAL_MAGIC: &[u8; 16] = b"cmac dstor jrnl\0";
const JOURNAL_LEN: usize = 128;
/// At the next start, at most this much stored after a compaction's snapshot is carried into
/// the new files; more is dropped (decoded and stored again when next wanted).
const TAIL_CARRY_MAX: u64 = 512 << 20;
/// A compaction's copy rate while the game plays.
const COMPACT_BYTES_A_SECOND: u64 = 64 << 20;
/// An index with more dead records than this (and than live ones) is compacted.
const DEAD_SLOTS_MANY: u64 = 16_384;

/// The status file the launcher reads (`<cache>\learning.txt`) and its reset marker.
pub(crate) const STATUS_FILE: &str = "learning.txt";
pub(crate) const RESET_MARK: &str = "learning-reset.txt";

/// 901's actions (`payload::learning::UPKEEP_WHAT`).
mod what {
    pub(super) const EVICTED: u8 = 1;
    pub(super) const COMPACTED: u8 = 2;
    pub(super) const TORN_TAIL: u8 = 4;
    pub(super) const IDENTITY: u8 = 5;
    pub(super) const CAP_LOWERED: u8 = 7;
    pub(super) const DRIVE_SHORT: u8 = 8;
}

// ---- use.bin records

/// One index slot's use, as `use.bin` holds it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct UseRecord {
    /// The last run it was used or stored in (0: never seen used).
    pub(super) last_run: u32,
    /// A3's cells, stored as A3 packs them (`(cx << 16 | cy) ^ 0x8000_8000`; 0: never placed).
    pub(super) first_cell: u32,
    pub(super) last_cell: u32,
    /// Runs it was used in, saturating at 255.
    pub(super) runs_used: u8,
    pub(super) flags: u8,
}

impl UseRecord {
    pub(super) fn encode(&self) -> [u8; USE_RECORD] {
        let mut b = [0u8; USE_RECORD];
        b[0..4].copy_from_slice(&self.last_run.to_le_bytes());
        b[4..8].copy_from_slice(&self.first_cell.to_le_bytes());
        b[8..12].copy_from_slice(&self.last_cell.to_le_bytes());
        b[12] = self.runs_used;
        b[13] = self.flags;
        let check = zlib_rs::crc32::crc32(0, &b[..14]) as u16;
        b[14..16].copy_from_slice(&check.to_le_bytes());
        b
    }

    /// `None` for an empty record or one whose check fails.
    pub(super) fn decode(b: &[u8; USE_RECORD]) -> Option<UseRecord> {
        if b.iter().all(|&x| x == 0) || zlib_rs::crc32::crc32(0, &b[..14]) as u16 != u16::from_le_bytes([b[14], b[15]]) {
            return None;
        }
        let word = |at: usize| u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]);
        Some(UseRecord { last_run: word(0), first_cell: word(4), last_cell: word(8), runs_used: b[12], flags: b[13] })
    }
}

/// One slot's use in memory (16 bytes).
#[derive(Default)]
struct UseCell {
    last_run: AtomicU32,
    /// `runs_used` (bits 0-7) | flags (8-15) | [`CELL_DIRTY`] (16).
    count_flags: AtomicU32,
    /// `first_cell` | `last_cell << 32`.
    cells: AtomicU64,
}

impl UseCell {
    fn record(&self) -> UseRecord {
        let cf = self.count_flags.load(Relaxed);
        let cells = self.cells.load(Relaxed);
        UseRecord {
            last_run: self.last_run.load(Relaxed),
            first_cell: cells as u32,
            last_cell: (cells >> 32) as u32,
            runs_used: cf as u8,
            flags: (cf >> 8) as u8,
        }
    }

    fn set(&self, r: UseRecord) {
        self.last_run.store(r.last_run, Relaxed);
        self.count_flags.store(u32::from(r.runs_used) | u32::from(r.flags) << 8, Relaxed);
        self.cells.store(u64::from(r.first_cell) | u64::from(r.last_cell) << 32, Relaxed);
    }

    fn blank(&self) -> bool {
        self.last_run.load(Relaxed) == 0 && self.count_flags.load(Relaxed) & !CELL_DIRTY == 0 && self.cells.load(Relaxed) == 0
    }
}

/// A cell's first use in this run is not written to `use.bin` yet (set by a hit without a
/// lock, collected by the writer's flush).
const CELL_DIRTY: u32 = 1 << 16;

/// The cells by slot, in chunks made once and never moved: a hit reads one without a lock
/// (review A A1-9); only the writer thread makes chunks.
struct Uses {
    chunks: Box<[OnceLock<Box<[UseCell]>>]>,
    /// A chunk with a [`CELL_DIRTY`] cell (so a flush looks only at those chunks).
    dirty_chunks: Box<[AtomicBool]>,
}

impl Uses {
    fn new() -> Self {
        Self {
            chunks: (0..MAX_CHUNKS).map(|_| OnceLock::new()).collect(),
            dirty_chunks: (0..MAX_CHUNKS).map(|_| AtomicBool::new(false)).collect(),
        }
    }

    /// Takes the slots whose cells are marked dirty, clearing the marks.
    fn take_dirty(&self, out: &mut Vec<u32>) {
        for (c, flag) in self.dirty_chunks.iter().enumerate() {
            if !flag.swap(false, Acquire) {
                continue;
            }
            let Some(cells) = self.chunks[c].get() else { continue };
            for (i, cell) in cells.iter().enumerate() {
                if cell.count_flags.fetch_and(!CELL_DIRTY, Acquire) & CELL_DIRTY != 0 {
                    out.push((c * CHUNK + i) as u32);
                }
            }
        }
    }

    #[inline]
    fn get(&self, slot: u32) -> Option<&UseCell> {
        let s = slot as usize;
        self.chunks.get(s / CHUNK)?.get()?.get(s % CHUNK)
    }

    fn ensure(&self, slot: u32) -> Option<&UseCell> {
        let s = slot as usize;
        self.chunks.get(s / CHUNK)?.get_or_init(|| (0..CHUNK).map(|_| UseCell::default()).collect()).get(s % CHUNK)
    }
}

/// The first 8 bytes of the BLAKE3 of an index's first record: `use.bin` belongs to that index.
fn anchor_of(record: &[u8]) -> u64 {
    let hash = blake3::hash(record);
    u64::from_le_bytes(hash.as_bytes()[..8].try_into().unwrap_or_default())
}

/// `use.bin`'s 64-byte header: magic, the store's identity, the run counter, this run's and
/// the last run's hit ‰, the anchor.
fn use_header(identity: &[u8; 32], run: u32, hit_now: u16, hit_last: u16, anchor: u64) -> [u8; USE_HEADER as usize] {
    let mut h = [0u8; USE_HEADER as usize];
    h[..16].copy_from_slice(USE_MAGIC);
    h[16..48].copy_from_slice(identity);
    h[48..52].copy_from_slice(&run.to_le_bytes());
    h[52..54].copy_from_slice(&hit_now.to_le_bytes());
    h[54..56].copy_from_slice(&hit_last.to_le_bytes());
    h[56..64].copy_from_slice(&anchor.to_le_bytes());
    h
}

// ---- the library

/// What [`Library::open`] needs from the store's load.
pub(super) struct Opened<'a> {
    pub(super) dir: &'a Path,
    pub(super) identity: [u8; 32],
    /// Index records read (live, dead and bad).
    pub(super) slots: u32,
    pub(super) first_record: Option<[u8; INDEX_RECORD]>,
    pub(super) map: &'a IndexMap,
    pub(super) data: &'a File,
    pub(super) data_end: u64,
    /// What [`recover`] did before the load.
    pub(super) recovered: Recovered,
    /// The store was emptied for another identity (its bytes before).
    pub(super) emptied: Option<u64>,
    /// Torn index bytes and unindexed data bytes the load cut.
    pub(super) cut: u64,
}

#[derive(Default)]
struct Compaction {
    running: bool,
    done_this_run: bool,
}

pub(super) struct Library {
    dir: PathBuf,
    identity: [u8; 32],
    /// The run counter `use.bin` had; this run is `header_run + 1` once it counts.
    header_run: u32,
    /// This run's number once it counts, else 0.
    run: AtomicU32,
    hit_last: u16,
    hit_before: u16,
    /// Of the index's first record (set when an empty index gets its first).
    anchor: AtomicU64,
    uses: Uses,
    dirty: Mutex<Vec<u32>>,
    use_file: Mutex<Option<File>>,
    /// Cleared after a `use.bin` write error: the store goes on, the learning stops.
    learning: AtomicBool,
    pub(super) live_bcpack: AtomicU64,
    pub(super) live_zlib: AtomicU64,
    /// Record bytes of dead (dropped or superseded) records still in `data.bin`.
    dead_bytes: AtomicU64,
    /// Space can be given back in place: `data.bin` is sparse or its drive has sparse files.
    pub(super) sparse: AtomicBool,
    /// `data.bin` is a sparse file (made one at the first punch, [`Library::make_sparse`]).
    made_sparse: AtomicBool,
    /// The live bytes were over the cap at the start (the player lowered it).
    over_cap_at_start: AtomicBool,
    evicted_keys: Mutex<HashSet<Key, BuildHasherDefault<KeyHasher>>>,
    stored_this_run: AtomicU64,
    thrash: AtomicU64,
    punched: AtomicU64,
    pub(super) bad_after_evict: AtomicU64,
    /// The data's end and the index slots, published with each change of the index map
    /// under its lock: a compaction's snapshot.
    snap_end: AtomicU64,
    snap_slots: AtomicU64,
    compaction: Mutex<Compaction>,
}

/// Saturating subtraction on an atomic.
fn sub(a: &AtomicU64, n: u64) {
    let _ = a.fetch_update(Relaxed, Relaxed, |v| Some(v.saturating_sub(n)));
}

impl Library {
    /// Opens (or makes) `use.bin` for the index just read, fills the cells (a record missing,
    /// damaged or of another index reads neutral: used one run ago, in one run), sums the
    /// live bytes from the map, notes whether `data.bin` can be made sparse, and reports the start's upkeep.
    pub(super) fn open(o: Opened<'_>) -> Library {
        let anchor = o.first_record.as_ref().map_or(0, |r| anchor_of(r));
        let path = o.dir.join(USE_FILE);
        let (mut header_run, mut hit_last, mut hit_before, mut records, mut torn) = (0u32, 0u16, 0u16, 0usize, 0u64);
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(FILE_SHARE_READ)
            .open(&path);
        let file = match file {
            Ok(file) => {
                let len = file.metadata().map_or(0, |m| m.len());
                let mut h = [0u8; USE_HEADER as usize];
                let valid = len >= USE_HEADER
                    && read_all_at(&file, &mut h, 0).is_ok()
                    && h[..16] == *USE_MAGIC
                    && h[16..48] == o.identity
                    && u64::from_le_bytes(h[56..64].try_into().unwrap_or_default()) == anchor;
                if valid {
                    header_run = u32::from_le_bytes(h[48..52].try_into().unwrap_or_default());
                    hit_last = u16::from_le_bytes([h[52], h[53]]);
                    hit_before = u16::from_le_bytes([h[54], h[55]]);
                    records = ((len - USE_HEADER) / USE_RECORD as u64) as usize;
                    let end = USE_HEADER + (records * USE_RECORD) as u64;
                    if len > end {
                        torn = len - end;
                        let _ = file.set_len(end);
                    }
                } else {
                    // Another index (a store emptied or compacted without it) or none yet.
                    let _ = file.set_len(0);
                    let _ = write_all_at(&file, &use_header(&o.identity, 0, 0, 0, anchor), 0);
                }
                Some(file)
            }
            Err(error) => {
                tracing::warn!(%error, "dstorage library: use.bin cannot be opened; the store is kept without learning");
                None
            }
        };
        let lib = Library {
            dir: o.dir.to_path_buf(),
            identity: o.identity,
            header_run,
            run: AtomicU32::new(0),
            hit_last,
            hit_before,
            anchor: AtomicU64::new(anchor),
            uses: Uses::new(),
            dirty: Mutex::new(Vec::new()),
            learning: AtomicBool::new(file.is_some()),
            use_file: Mutex::new(file),
            live_bcpack: AtomicU64::new(0),
            live_zlib: AtomicU64::new(0),
            dead_bytes: AtomicU64::new(0),
            sparse: AtomicBool::new(is_sparse(o.data) || drive_has_sparse(o.data)),
            made_sparse: AtomicBool::new(is_sparse(o.data)),
            over_cap_at_start: AtomicBool::new(false),
            evicted_keys: Mutex::new(HashSet::default()),
            stored_this_run: AtomicU64::new(0),
            thrash: AtomicU64::new(0),
            punched: AtomicU64::new(0),
            bad_after_evict: AtomicU64::new(0),
            snap_end: AtomicU64::new(o.data_end),
            snap_slots: AtomicU64::new(u64::from(o.slots)),
            compaction: Mutex::new(Compaction::default()),
        };
        lib.fill(o.slots, records);
        let (mut bcpack, mut zlib) = (0u64, 0u64);
        for (key, loc) in o.map {
            if key.plain_zlib() {
                zlib += loc.record_len();
            } else {
                bcpack += loc.record_len();
            }
        }
        lib.live_bcpack.store(bcpack, Relaxed);
        lib.live_zlib.store(zlib, Relaxed);
        lib.dead_bytes.store(o.data_end.saturating_sub(HEADER).saturating_sub(bcpack + zlib), Relaxed);
        tracing::info!(
            run = header_run + 1,
            slots = o.slots,
            learned_slots = records.min(o.slots as usize),
            live_gb = (bcpack + zlib) as f64 / (1u64 << 30) as f64,
            dead_gb = lib.dead_bytes.load(Relaxed) as f64 / (1u64 << 30) as f64,
            sparse = lib.sparse.load(Relaxed),
            recovered = ?o.recovered,
            "dstorage library: read (a run counts at its first hit or stored entry)"
        );
        // The start's upkeep, for the black box.
        let entries = o.map.len() as u64;
        let mib = (bcpack + zlib) >> 20;
        if let Some(had) = o.emptied {
            lib.upkeep(LibraryUpkeep { what: what::IDENTITY, mib: had >> 20, ..LibraryUpkeep::default() }, None);
        }
        if o.cut + torn > 0 {
            lib.upkeep(
                LibraryUpkeep { what: what::TORN_TAIL, mib: (o.cut + torn) >> 20, entries_after: entries, mib_after: mib, ..LibraryUpkeep::default() },
                Some(format!("cut_bytes={}", o.cut + torn)),
            );
        }
        if let Recovered::Swapped { carried, dropped_tail } = o.recovered {
            lib.upkeep(
                LibraryUpkeep { what: what::COMPACTED, entries: carried, entries_after: entries, mib_after: mib, ..LibraryUpkeep::default() },
                Some(format!("applied_at_start=1; carried={carried}; dropped_tail={}", u8::from(dropped_tail))),
            );
        }
        if let Some(cache) = o.dir.parent() {
            for reset in take_reset_marks(cache) {
                super::super::bb::learning_reset(reset);
            }
        }
        lib
    }

    /// Every slot's cell from `use.bin`'s first `records` records, the rest neutral.
    fn fill(&self, slots: u32, records: usize) {
        let neutral = UseRecord { last_run: self.header_run, runs_used: 1, ..UseRecord::default() };
        let guard = self.use_file.lock().unwrap_or_else(|e| e.into_inner());
        let file = guard.as_ref();
        let readable = records.min(slots as usize);
        let mut buf = vec![0u8; CHUNK * USE_RECORD];
        let mut slot = 0usize;
        while slot < slots as usize {
            let take = (slots as usize - slot).min(CHUNK);
            let mut from_file = readable.saturating_sub(slot).min(take);
            if from_file > 0
                && !file.is_some_and(|f| read_all_at(f, &mut buf[..from_file * USE_RECORD], USE_HEADER + (slot * USE_RECORD) as u64).is_ok())
            {
                from_file = 0;
            }
            for i in 0..take {
                let record = if i < from_file {
                    let bytes: &[u8; USE_RECORD] = buf[i * USE_RECORD..(i + 1) * USE_RECORD].try_into().unwrap_or(&[0; USE_RECORD]);
                    UseRecord::decode(bytes).unwrap_or(neutral)
                } else {
                    neutral
                };
                if let Some(cell) = self.uses.ensure((slot + i) as u32) {
                    cell.set(record);
                }
            }
            slot += take;
        }
    }

    /// This run's number, counting the run now if it did not count yet.
    pub(super) fn run_now(&self) -> u32 {
        let run = self.run.load(Relaxed);
        if run != 0 {
            return run;
        }
        let pending = self.header_run.wrapping_add(1).max(1);
        match self.run.compare_exchange(0, pending, Relaxed, Relaxed) {
            Ok(_) => pending,
            Err(now) => now,
        }
    }

    /// The run's number for the black box: this run's once it counts, else the last one's.
    pub(super) fn run_number(&self) -> u32 {
        match self.run.load(Relaxed) {
            0 => self.header_run,
            run => run,
        }
    }

    /// The last run's and the run before's hit ‰.
    pub(super) fn hit_history(&self) -> (u16, u16) {
        (self.hit_last, self.hit_before)
    }

    pub(super) fn live_bytes(&self) -> u64 {
        self.live_bcpack.load(Relaxed) + self.live_zlib.load(Relaxed)
    }

    /// A hit on `slot` (hot path): one atomic load once the entry was used in this run.
    #[inline]
    pub(super) fn touch(&self, slot: u32) {
        let Some(cell) = self.uses.get(slot) else { return };
        let run = self.run.load(Relaxed);
        if run != 0 && cell.last_run.load(Relaxed) == run {
            return;
        }
        self.first_use(cell, slot);
    }

    #[cold]
    fn first_use(&self, cell: &UseCell, slot: u32) {
        let run = self.run_now();
        if cell.last_run.swap(run, Relaxed) == run {
            return;
        }
        // No lock on a hit (the plan's A1-9; review of waves 0-2): the cell is marked dirty
        // and the writer's flush collects it.
        let _ = cell.count_flags.fetch_update(Release, Relaxed, |w| Some((if (w & 0xff) < 0xff { w + 1 } else { w }) | CELL_DIRTY));
        if let Some(flag) = self.uses.dirty_chunks.get(slot as usize / CHUNK) {
            flag.store(true, Release);
        }
    }

    /// The use record of `slot` (neutral if it has none).
    fn use_of(&self, slot: u32) -> UseRecord {
        self.uses.get(slot).map_or(UseRecord { last_run: self.header_run, runs_used: 1, ..UseRecord::default() }, UseCell::record)
    }

    /// Entries the writer just stored (before they are published): used in this run, their
    /// bytes live.
    pub(super) fn stored(&self, committed: &[(Key, Loc)]) {
        let run = self.run_now();
        let thrash = {
            let evicted = self.evicted_keys.lock().unwrap_or_else(|e| e.into_inner());
            if evicted.is_empty() { 0 } else { committed.iter().filter(|(k, _)| evicted.contains(k)).count() as u64 }
        };
        let mut dirty = self.dirty.lock().unwrap_or_else(|e| e.into_inner());
        for (key, loc) in committed {
            let zlib = key.plain_zlib();
            if loc.slot == 0 {
                // The index's first record: `use.bin` belongs to this index from now on.
                self.anchor.store(anchor_of(&index_record(key, loc)), Relaxed);
            }
            if let Some(cell) = self.uses.ensure(loc.slot) {
                cell.set(UseRecord { last_run: run, runs_used: 1, flags: if zlib { USE_ZLIB } else { 0 }, ..UseRecord::default() });
                dirty.push(loc.slot);
            }
            if zlib {
                self.live_zlib.fetch_add(loc.record_len(), Relaxed);
            } else {
                self.live_bcpack.fetch_add(loc.record_len(), Relaxed);
            }
        }
        drop(dirty);
        self.stored_this_run.fetch_add(committed.len() as u64, Relaxed);
        self.thrash.fetch_add(thrash, Relaxed);
    }

    /// An entry that left the index (its record did not check): its bytes are dead.
    pub(super) fn forget(&self, key: &Key, loc: &Loc) {
        sub(if key.plain_zlib() { &self.live_zlib } else { &self.live_bcpack }, loc.record_len());
        self.dead_bytes.fetch_add(loc.record_len(), Relaxed);
        if let Some(cell) = self.uses.get(loc.slot) {
            cell.count_flags.fetch_or(u32::from(USE_DEAD) << 8, Relaxed);
        }
    }

    /// The data's end and the index's slots as of the map's last change (called under the
    /// index's write lock).
    pub(super) fn publish(&self, files: &Files) {
        self.snap_end.store(files.data_end, Relaxed);
        self.snap_slots.store((files.index_end - HEADER) / INDEX_RECORD as u64, Relaxed);
    }

    /// Writes the pages of `use.bin` with a changed record, and the header once the run
    /// counts. A write error stops the learning for the run (the store goes on).
    pub(super) fn flush(&self, hit_now: u16) {
        let guard = self.use_file.lock().unwrap_or_else(|e| e.into_inner());
        self.flush_into(guard.as_ref(), hit_now);
    }

    /// [`Library::flush`] unless another thread holds the file (at exit).
    fn try_flush(&self, hit_now: u16) {
        if let Ok(guard) = self.use_file.try_lock() {
            self.flush_into(guard.as_ref(), hit_now);
        }
    }

    fn flush_into(&self, file: Option<&File>, hit_now: u16) {
        if !self.learning.load(Relaxed) {
            return;
        }
        let Some(file) = file else { return };
        let mut slots = std::mem::take(&mut *self.dirty.lock().unwrap_or_else(|e| e.into_inner()));
        self.uses.take_dirty(&mut slots);
        let run = self.run.load(Relaxed);
        if slots.is_empty() && run == 0 {
            return;
        }
        let result = self.write_pages(file, &mut slots).and_then(|()| {
            if run != 0 {
                write_all_at(file, &use_header(&self.identity, run, hit_now, self.hit_last, self.anchor.load(Relaxed)), 0)
            } else {
                Ok(())
            }
        });
        if let Err(error) = result {
            self.learning.store(false, Relaxed);
            tracing::warn!(%error, "dstorage library: use.bin cannot be written; no more learning in this run (the store goes on)");
        }
    }

    fn write_pages(&self, file: &File, slots: &mut Vec<u32>) -> std::io::Result<()> {
        slots.sort_unstable();
        slots.dedup();
        let mut buf = Vec::with_capacity(USE_PAGE * USE_RECORD);
        let mut i = 0;
        while i < slots.len() {
            let page = slots[i] as usize / USE_PAGE;
            while i < slots.len() && slots[i] as usize / USE_PAGE == page {
                i += 1;
            }
            buf.clear();
            for slot in page * USE_PAGE..(page + 1) * USE_PAGE {
                match self.uses.get(slot as u32) {
                    Some(cell) if !cell.blank() => buf.extend_from_slice(&cell.record().encode()),
                    _ => buf.extend_from_slice(&[0; USE_RECORD]),
                }
            }
            write_all_at(file, &buf, USE_HEADER + (page * USE_PAGE * USE_RECORD) as u64)?;
        }
        Ok(())
    }

    /// One 901 event, with a note of the run's thrash and space given back.
    fn upkeep(&self, event: LibraryUpkeep, extra: Option<String>) {
        let note = format!(
            "thrash={}; stored={}; punched_mib={}; bad_after_evict={}{}",
            self.thrash.load(Relaxed),
            self.stored_this_run.load(Relaxed),
            self.punched.load(Relaxed) >> 20,
            self.bad_after_evict.load(Relaxed),
            extra.map_or_else(String::new, |e| format!("; {e}"))
        );
        super::super::bb::library_upkeep(event, note);
    }
}

// ---- dropping entries

/// One entry that could be dropped.
#[derive(Clone, Copy)]
pub(super) struct Candidate {
    pub(super) key: Key,
    pub(super) loc: Loc,
    pub(super) used: UseRecord,
}

/// Orders `candidates` coldest first and says how many of the first are dropped to free
/// `need` bytes: entries used or stored in run `run` are taken out first (never dropped);
/// then unused for the most runs, fewest runs used, the oldest record, the key. Pure.
pub(super) fn pick_victims(run: u32, candidates: &mut Vec<Candidate>, need: u64) -> usize {
    candidates.retain(|c| c.used.last_run < run);
    candidates.sort_unstable_by(|a, b| {
        (run - b.used.last_run)
            .cmp(&(run - a.used.last_run))
            .then(a.used.runs_used.cmp(&b.used.runs_used))
            .then(a.loc.offset.cmp(&b.loc.offset))
            .then(a.key.0.cmp(&b.key.0))
    });
    let (mut freed, mut n) = (0u64, 0usize);
    for c in candidates.iter() {
        if freed >= need {
            break;
        }
        freed += c.loc.record_len();
        n += 1;
    }
    n
}

/// What one eviction did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Evicted {
    pub(super) entries: u64,
    pub(super) bytes: u64,
    pub(super) punched: u64,
    /// The coldest entry kept: runs since it was used, and its runs used.
    pub(super) coldest_runs: u64,
    pub(super) coldest_uses: u64,
}

/// A tombstone for `key`: the key, [`TOMBSTONE`], zero lengths, its own CRC.
fn tombstone(key: &Key) -> [u8; INDEX_RECORD] {
    index_record(key, &Loc { offset: TOMBSTONE, path_len: 0, len: 0, crc: 0, slot: 0 })
}

/// Drops the coldest entries of one kind (`zlib`: plain zlib, else BCPack) until `need`
/// bytes are freed: their tombstones in one index write, then out of the map, then their
/// space given back. A write error is returned (the writer stops for the run).
pub(super) fn evict(store: &Store, lib: &Library, files: &mut Files, zlib: bool, need: u64) -> std::io::Result<Evicted> {
    evict_with(store, lib, files, zlib, need, || {})
}

/// [`evict`], with `picked` called once the victims are picked (a test's hit lands there).
pub(super) fn evict_with(
    store: &Store,
    lib: &Library,
    files: &mut Files,
    zlib: bool,
    need: u64,
    picked: impl FnOnce(),
) -> std::io::Result<Evicted> {
    let run = lib.run_now();
    let mut candidates: Vec<Candidate> = {
        let index = store.index.read().unwrap_or_else(|e| e.into_inner());
        index
            .iter()
            .filter(|(k, _)| k.plain_zlib() == zlib)
            .map(|(k, l)| Candidate { key: *k, loc: *l, used: lib.use_of(l.slot) })
            .collect()
    };
    let n = pick_victims(run, &mut candidates, need);
    let coldest = candidates.get(n).map_or((0, 0), |c| (u64::from(run - c.used.last_run), u64::from(c.used.runs_used)));
    candidates.truncate(n);
    if n == 0 {
        return Ok(Evicted::default());
    }
    picked();
    let (mut entries, mut bytes) = (0u64, 0u64);
    let mut dead = Vec::with_capacity(n);
    {
        // Under the write lock no hit can find a victim: one that a hit used since it was
        // picked (`touch` set this run) is kept, and only the rest get tombstones (review of
        // waves 0-2: the plan's "used in this run is never dropped"). The tombstones are
        // written before the keys leave the map: killed after this, the next start reads the
        // same state.
        let mut index = store.index.write().unwrap_or_else(|e| e.into_inner());
        candidates.retain(|c| index.get(&c.key) == Some(&c.loc) && lib.use_of(c.loc.slot).last_run < run);
        let mut buf = Vec::with_capacity(candidates.len() * INDEX_RECORD);
        for c in &candidates {
            buf.extend_from_slice(&tombstone(&c.key));
        }
        write_all_at(&files.index, &buf, files.index_end)?;
        files.index_end += buf.len() as u64;
        for c in &candidates {
            index.remove(&c.key);
            entries += 1;
            bytes += c.loc.record_len();
            dead.push((c.loc.offset, c.loc.offset + c.loc.record_len()));
        }
        lib.publish(files);
        ENTRIES.store(index.len() as u64, Relaxed);
    }
    sub(if zlib { &lib.live_zlib } else { &lib.live_bcpack }, bytes);
    if zlib {
        sub(&ZLIB_BYTES, bytes);
    }
    lib.dead_bytes.fetch_add(bytes, Relaxed);
    {
        let mut evicted = lib.evicted_keys.lock().unwrap_or_else(|e| e.into_inner());
        for c in &candidates {
            if let Some(cell) = lib.uses.get(c.loc.slot) {
                cell.count_flags.fetch_or(u32::from(USE_DEAD) << 8, Relaxed);
            }
            if evicted.len() < EVICTED_REMEMBERED {
                evicted.insert(c.key);
            }
        }
    }
    let punched = if lib.sparse.load(Relaxed) && lib.make_sparse(&files.data) {
        match punch(&files.data, &mut dead) {
            Ok(freed) => freed,
            Err(error) => {
                lib.sparse.store(false, Relaxed);
                tracing::warn!(%error, "dstorage library: space cannot be given back in place; a later compaction will");
                0
            }
        }
    } else {
        0
    };
    lib.punched.fetch_add(punched, Relaxed);
    Ok(Evicted { entries, bytes, punched, coldest_runs: coldest.0, coldest_uses: coldest.1 })
}

/// With the library on, before a batch is written: past a kind's cap, drops that kind's
/// coldest entries down to 90% of the cap less the batch (one pass frees about a tenth, so
/// passes are rare); with a sparse data file, short of the drive's reserve, drops enough to
/// leave it 2 GiB more. A cap of 0 drops nothing (the batch is then refused, as without the
/// library).
pub(super) fn make_room(
    store: &Store,
    lib: &Library,
    files: &mut Files,
    batch: &[Entry],
    room: &mut Room,
    dir: &Path,
) -> std::io::Result<()> {
    let (mut add_bcpack, mut add_zlib) = (0u64, 0u64);
    for e in batch {
        let len = (RECORD_HEAD + e.path.len() + e.bytes.0.len()) as u64;
        if e.key.plain_zlib() {
            add_zlib += len;
        } else {
            add_bcpack += len;
        }
    }
    for (zlib, add, cap) in [(false, add_bcpack, store.cap), (true, add_zlib, store.zlib_cap)] {
        let live = if zlib { lib.live_zlib.load(Relaxed) } else { lib.live_bcpack.load(Relaxed) };
        if add == 0 || cap == 0 || live.saturating_add(add) <= cap {
            continue;
        }
        let lowered = !zlib && live > cap && !lib.over_cap_at_start.swap(true, Relaxed);
        let target = (cap / 10 * 9).saturating_sub(add);
        let began = Instant::now();
        let e = evict(store, lib, files, zlib, live.saturating_sub(target))?;
        report_eviction(store, lib, if lowered { what::CAP_LOWERED } else { what::EVICTED }, e, began);
    }
    let add = add_bcpack + add_zlib;
    if add > 0
        && lib.sparse.load(Relaxed)
        && !room.allows(files.data_end, add, || crate::modules::storage::disk_free(dir))
    {
        let free = crate::modules::storage::disk_free(dir).unwrap_or(0);
        let short = (KEEP_FREE + (2 << 30) + add).saturating_sub(free);
        if short > 0 {
            let began = Instant::now();
            let e = evict(store, lib, files, false, short)?;
            report_eviction(store, lib, what::DRIVE_SHORT, e, began);
        }
        // Look at the drive again for the batch.
        *room = Room::new();
    }
    Ok(())
}

fn report_eviction(store: &Store, lib: &Library, what: u8, e: Evicted, began: Instant) {
    if e.entries == 0 {
        return;
    }
    let entries_after = store.index.read().unwrap_or_else(|e| e.into_inner()).len() as u64;
    tracing::info!(
        entries = e.entries,
        mb = e.bytes >> 20,
        punched_mb = e.punched >> 20,
        entries_after,
        live_gb = lib.live_bytes() as f64 / (1u64 << 30) as f64,
        cap_gb = store.cap >> 30,
        coldest_kept_runs = e.coldest_runs,
        why = what,
        "dstorage library: dropped the coldest entries"
    );
    lib.upkeep(
        LibraryUpkeep {
            what,
            entries: e.entries,
            entries_after,
            mib: e.bytes >> 20,
            mib_after: lib.live_bytes() >> 20,
            coldest_runs: e.coldest_runs,
            coldest_uses: e.coldest_uses,
            ms: began.elapsed().as_millis() as u64,
        },
        // Which way the space went back: punched in place (sparse) or left for a compaction.
        Some(format!("sparse={}; punched_now_mib={}", u8::from(lib.sparse.load(Relaxed)), e.punched >> 20)),
    );
}

// ---- giving space back in place

/// Whether `file` is a sparse file already (an earlier run punched it).
fn is_sparse(file: &File) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_SPARSE_FILE: u32 = 0x200;
    file.metadata().is_ok_and(|m| m.file_attributes() & FILE_ATTRIBUTE_SPARSE_FILE != 0)
}

/// Whether `file`'s drive has sparse files (NTFS, ReFS; not exFAT or FAT32).
fn drive_has_sparse(file: &File) -> bool {
    use windows_sys::Win32::Storage::FileSystem::GetVolumeInformationByHandleW;
    const FILE_SUPPORTS_SPARSE_FILES: u32 = 0x40;
    let mut flags = 0u32;
    // SAFETY: a handle we own; only the flags are asked for (no buffers).
    let ok = unsafe {
        GetVolumeInformationByHandleW(
            file.as_raw_handle(),
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut flags,
            std::ptr::null_mut(),
            0,
        )
    };
    ok != 0 && flags & FILE_SUPPORTS_SPARSE_FILES != 0
}

impl Library {
    /// Makes `data.bin` sparse before its first punch: whether it is one. Where that is
    /// refused, space is no longer given back in place in this run (a compaction will).
    fn make_sparse(&self, data: &File) -> bool {
        if self.made_sparse.load(Relaxed) {
            return true;
        }
        if set_sparse(data) {
            self.made_sparse.store(true, Relaxed);
            return true;
        }
        self.sparse.store(false, Relaxed);
        tracing::warn!("dstorage library: data.bin cannot be made sparse; a later compaction gives the space back");
        false
    }
}

/// Makes `file` a sparse file (NTFS; not on exFAT or FAT32): whether it is one.
fn set_sparse(file: &File) -> bool {
    use windows_sys::Win32::System::IO::DeviceIoControl;
    use windows_sys::Win32::System::Ioctl::FSCTL_SET_SPARSE;
    let mut returned = 0u32;
    // SAFETY: a handle we own; no buffers (no input means "set sparse"); synchronous.
    let ok = unsafe {
        DeviceIoControl(
            file.as_raw_handle(),
            FSCTL_SET_SPARSE,
            std::ptr::null(),
            0,
            std::ptr::null_mut(),
            0,
            &mut returned,
            std::ptr::null_mut(),
        )
    };
    ok != 0
}

/// Frees `[start, end)` of a sparse file.
fn zero_data(file: &File, start: u64, end: u64) -> std::io::Result<()> {
    use windows_sys::Win32::System::IO::DeviceIoControl;
    use windows_sys::Win32::System::Ioctl::{FILE_ZERO_DATA_INFORMATION, FSCTL_SET_ZERO_DATA};
    let info = FILE_ZERO_DATA_INFORMATION { FileOffset: start as i64, BeyondFinalZero: end as i64 };
    let mut returned = 0u32;
    // SAFETY: `info` lives through the call and is the size passed; synchronous.
    let ok = unsafe {
        DeviceIoControl(
            file.as_raw_handle(),
            FSCTL_SET_ZERO_DATA,
            (&raw const info).cast(),
            size_of_val(&info) as u32,
            std::ptr::null_mut(),
            0,
            &mut returned,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }
}

/// The whole [`PUNCH_UNIT`] blocks inside each merged dead range, `[start, end)`. Pure.
pub(super) fn punch_ranges(dead: &mut [(u64, u64)]) -> Vec<(u64, u64)> {
    dead.sort_unstable();
    let mut merged: Vec<(u64, u64)> = Vec::with_capacity(dead.len());
    for &(a, b) in dead.iter() {
        match merged.last_mut() {
            Some(last) if a <= last.1 => last.1 = last.1.max(b),
            _ => merged.push((a, b)),
        }
    }
    merged
        .into_iter()
        .filter_map(|(a, b)| {
            let start = a.div_ceil(PUNCH_UNIT) * PUNCH_UNIT;
            let end = b / PUNCH_UNIT * PUNCH_UNIT;
            (start < end).then_some((start, end))
        })
        .collect()
}

/// Frees the whole 64 KiB blocks inside the dead records (neighbours joined, so small records
/// free blocks once their neighbours are dead too); the bytes freed. Only on a sparse file: on
/// another the call writes zeros and frees nothing.
pub(super) fn punch(file: &File, dead: &mut [(u64, u64)]) -> std::io::Result<u64> {
    let mut freed = 0;
    for (start, end) in punch_ranges(dead) {
        zero_data(file, start, end)?;
        freed += end - start;
    }
    Ok(freed)
}

/// `from` put in place of `to` (`MoveFileExW`, replacing it, write-through): whether the
/// write-through rename ran. Where it fails (a drive or filter that refuses the flag) the plain
/// rename is tried once. Windows documents `MOVEFILE_WRITE_THROUGH` as flushing a move done
/// as a copy (another drive); a rename on the same NTFS drive is a logged metadata change,
/// so the flag adds no wait there.
pub(super) fn rename_durable(from: &Path, to: &Path) -> std::io::Result<bool> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW};
    let wide = |p: &Path| -> Vec<u16> { p.as_os_str().encode_wide().chain([0]).collect() };
    let (a, b) = (wide(from), wide(to));
    // SAFETY: two NUL-terminated paths that live through the call.
    if unsafe { MoveFileExW(a.as_ptr(), b.as_ptr(), MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH) } != 0 {
        return Ok(true);
    }
    let error = std::io::Error::last_os_error();
    if !from.exists() {
        return Err(error);
    }
    std::fs::rename(from, to).map(|()| false)
}

/// How a background thread's priority was lowered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Lowered {
    /// Background mode: low CPU, I/O and memory priority (`THREAD_MODE_BACKGROUND_BEGIN`).
    Background,
    /// Only the CPU priority (`THREAD_PRIORITY_LOWEST`).
    Lowest,
    /// Neither call was taken.
    Normal,
}

impl Lowered {
    fn name(self) -> &'static str {
        match self {
            Lowered::Background => "background",
            Lowered::Lowest => "lowest",
            Lowered::Normal => "normal",
        }
    }
}

/// Lowers the calling thread (the compaction's): background mode, so its reads and writes
/// also go behind the game's on the drive; else the lowest CPU priority.
pub(super) fn lower_this_thread() -> Lowered {
    use windows_sys::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN, THREAD_PRIORITY_LOWEST,
    };
    // SAFETY: the pseudo handle of the calling thread.
    unsafe {
        if SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN) != 0 {
            Lowered::Background
        } else if SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST) != 0 {
            Lowered::Lowest
        } else {
            Lowered::Normal
        }
    }
}

/// The bytes a file takes on its drive (a sparse file's allocated bytes).
fn allocated(path: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetCompressedFileSizeW;
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut high = 0u32;
    // SAFETY: a NUL-terminated path and a valid output.
    let low = unsafe { GetCompressedFileSizeW(wide.as_ptr(), &mut high) };
    if low == u32::MAX && std::io::Error::last_os_error().raw_os_error().unwrap_or(0) != 0 {
        return None;
    }
    Some(u64::from(high) << 32 | u64::from(low))
}

// ---- the writer's upkeep

/// When the writer last did each kind of upkeep.
pub(super) struct Ticker {
    flushed: Instant,
    minute: Instant,
}

impl Ticker {
    pub(super) fn new() -> Self {
        let now = Instant::now();
        Self { flushed: now, minute: now }
    }
}

/// The writer's upkeep with the library on, between batches and after [`TICK`] without
/// work: `use.bin` every ten seconds; once a minute the status file and a look at whether a
/// compaction is due. `last`: the writer stops (everything now).
pub(super) fn tick(store: &Store, lib: &Library, files: &Files, dir: &Path, t: &mut Ticker, last: bool) {
    // The start's 901 and 905 go out here too, so they reach the black box whenever the
    // library is on (its own ticks only run where the streaming is measured).
    super::super::bb::drain();
    if last || t.flushed.elapsed() >= TICK {
        lib.flush(super::hit_permille());
        t.flushed = Instant::now();
    }
    if last || t.minute.elapsed() >= MINUTE {
        t.minute = Instant::now();
        if let Some(cache) = dir.parent() {
            write_status(cache, store, lib);
        }
        if !last {
            maybe_compact(store, lib, files, dir);
        }
    }
}

/// At the end of a run (`super::at_exit`).
pub(super) fn at_exit(store: &Store, lib: &Library) {
    super::super::bb::drain();
    lib.try_flush(super::hit_permille());
    if let Some(cache) = lib.dir.parent() {
        write_status(cache, store, lib);
    }
}

// ---- copy compaction (rare) and the roll-forward at the next start

/// Whether a copy compaction is due. Pure.
pub(super) fn compaction_due(sparse: bool, live: u64, dead: u64, physical: u64, dead_slots: u64, entries: u64) -> bool {
    (!sparse && dead > (2u64 << 30).max(live / 4))
        || (sparse && physical > live + live / 4 + (1 << 30))
        || (dead_slots > entries && dead_slots > DEAD_SLOTS_MANY)
}

/// Starts a compaction on a thread of its own when one is due, at most once a run and only
/// for the process's store.
fn maybe_compact(store: &Store, lib: &Library, files: &Files, dir: &Path) {
    let live = lib.live_bytes();
    let slots = (files.index_end - HEADER) / INDEX_RECORD as u64;
    let entries = store.index.read().unwrap_or_else(|e| e.into_inner()).len() as u64;
    let sparse = lib.sparse.load(Relaxed);
    let physical = if sparse { allocated(&store.data).unwrap_or(files.data_end) } else { files.data_end };
    if !compaction_due(sparse, live, lib.dead_bytes.load(Relaxed), physical, slots.saturating_sub(entries), entries) {
        return;
    }
    if crate::modules::storage::disk_free(dir).unwrap_or(0) < live + KEEP_FREE + (1 << 30) {
        return;
    }
    let Some(store) = STORE.get().filter(|s| std::ptr::eq(*s, store)) else { return };
    {
        let mut c = lib.compaction.lock().unwrap_or_else(|e| e.into_inner());
        if c.running || c.done_this_run {
            return;
        }
        c.running = true;
    }
    let dir = dir.to_path_buf();
    let started = std::thread::Builder::new().name("dstorage library".into()).spawn(move || {
        let Some(lib) = store.library() else { return };
        let lowered = lower_this_thread();
        let began = Instant::now();
        let mut pacer = Pacer::new();
        let result = compact_with(store, lib, &dir, |bytes| pacer.pace(bytes));
        let mut c = lib.compaction.lock().unwrap_or_else(|e| e.into_inner());
        c.running = false;
        c.done_this_run = true;
        drop(c);
        match result {
            Ok(done) => {
                tracing::info!(
                    records = done.records,
                    gb = done.bytes as f64 / (1u64 << 30) as f64,
                    skipped_bad = done.skipped_bad,
                    s = began.elapsed().as_secs(),
                    priority = lowered.name(),
                    journal_write_through = done.write_through,
                    "dstorage library: compacted; the new files are put in place at the next start"
                );
                lib.upkeep(
                    LibraryUpkeep {
                        what: what::COMPACTED,
                        entries: done.records,
                        entries_after: done.records,
                        mib: done.bytes >> 20,
                        mib_after: lib.live_bytes() >> 20,
                        ms: began.elapsed().as_millis() as u64,
                        ..LibraryUpkeep::default()
                    },
                    Some(format!(
                        "skipped_bad={}; priority={}; journal_write_through={}",
                        done.skipped_bad,
                        lowered.name(),
                        u8::from(done.write_through)
                    )),
                );
            }
            Err(error) => {
                for name in [DATA_NEXT, INDEX_NEXT, USE_NEXT, JOURNAL_TMP] {
                    let _ = std::fs::remove_file(dir.join(name));
                }
                tracing::warn!(%error, priority = lowered.name(), "dstorage library: a compaction failed; the store is as it was");
            }
        }
    });
    if started.is_err() {
        let mut c = lib.compaction.lock().unwrap_or_else(|e| e.into_inner());
        c.running = false;
    }
}

/// A compaction's pace: it waits while the game's reads are under way or the writer has
/// work, and copies no faster than [`COMPACT_BYTES_A_SECOND`].
struct Pacer {
    began: Instant,
    bytes: u64,
}

impl Pacer {
    fn new() -> Self {
        Self { began: Instant::now(), bytes: 0 }
    }

    fn pace(&mut self, bytes: u64) {
        while super::super::reads_under_way() || PENDING.load(Relaxed) > 0 {
            std::thread::sleep(Duration::from_millis(5));
        }
        self.bytes += bytes;
        let due = Duration::from_secs_f64(self.bytes as f64 / COMPACT_BYTES_A_SECOND as f64);
        if let Some(ahead) = due.checked_sub(self.began.elapsed()) {
            std::thread::sleep(ahead);
        }
    }
}

/// What a compaction wrote.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Compacted {
    pub(super) records: u64,
    pub(super) bytes: u64,
    pub(super) skipped_bad: u64,
    /// The journal went in place through the write-through rename ([`rename_durable`]).
    pub(super) write_through: bool,
}

/// `compact.journal`: the three new files' lengths, where the snapshot ended in the old ones,
/// and the new index's hash, under its own CRC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Journal {
    identity: [u8; 32],
    /// The old data's end and index slots at the snapshot.
    end: u64,
    slots: u32,
    data_len: u64,
    index_len: u64,
    use_len: u64,
    index_hash: [u8; 32],
}

impl Journal {
    fn encode(&self) -> [u8; JOURNAL_LEN] {
        let mut b = [0u8; JOURNAL_LEN];
        b[..16].copy_from_slice(JOURNAL_MAGIC);
        b[16..48].copy_from_slice(&self.identity);
        b[48..56].copy_from_slice(&self.end.to_le_bytes());
        b[56..60].copy_from_slice(&self.slots.to_le_bytes());
        b[64..72].copy_from_slice(&self.data_len.to_le_bytes());
        b[72..80].copy_from_slice(&self.index_len.to_le_bytes());
        b[80..88].copy_from_slice(&self.use_len.to_le_bytes());
        b[88..120].copy_from_slice(&self.index_hash);
        let crc = zlib_rs::crc32::crc32(0, &b[..JOURNAL_LEN - 4]);
        b[JOURNAL_LEN - 4..].copy_from_slice(&crc.to_le_bytes());
        b
    }

    fn decode(b: &[u8]) -> Option<Journal> {
        if b.len() != JOURNAL_LEN
            || b[..16] != *JOURNAL_MAGIC
            || zlib_rs::crc32::crc32(0, &b[..JOURNAL_LEN - 4]) != u32::from_le_bytes(b[JOURNAL_LEN - 4..].try_into().ok()?)
        {
            return None;
        }
        let u64_at = |at: usize| u64::from_le_bytes(b[at..at + 8].try_into().unwrap_or_default());
        Some(Journal {
            identity: b[16..48].try_into().ok()?,
            end: u64_at(48),
            slots: u32::from_le_bytes(b[56..60].try_into().ok()?),
            data_len: u64_at(64),
            index_len: u64_at(72),
            use_len: u64_at(80),
            index_hash: b[88..120].try_into().ok()?,
        })
    }
}

/// Copies every live record (each checked as a hit is; one that fails is skipped and
/// counted, never copied) to `data.next.bin`, writes `index.next.bin` and `use.next.bin`
/// (the uses learned so far, renumbered), makes them durable, then writes the journal. This
/// run goes on serving from the old files, which a compaction never writes; the next start
/// puts the new ones in place ([`recover`]). `pace` is called before each record with its
/// length.
pub(super) fn compact_with(store: &Store, lib: &Library, dir: &Path, mut pace: impl FnMut(u64)) -> std::io::Result<Compacted> {
    for name in [DATA_NEXT, INDEX_NEXT, USE_NEXT, JOURNAL, JOURNAL_TMP] {
        let _ = std::fs::remove_file(dir.join(name));
    }
    let (mut snapshot, end, slots) = {
        let index = store.index.read().unwrap_or_else(|e| e.into_inner());
        let snapshot: Vec<(Key, Loc)> = index.iter().map(|(k, l)| (*k, *l)).collect();
        (snapshot, lib.snap_end.load(Relaxed), lib.snap_slots.load(Relaxed))
    };
    snapshot.sort_unstable_by_key(|(_, l)| l.offset);
    let create = |name: &str| OpenOptions::new().read(true).write(true).create_new(true).open(dir.join(name));
    let (data_next, index_next, use_next) = (create(DATA_NEXT)?, create(INDEX_NEXT)?, create(USE_NEXT)?);
    let header = file_header(&lib.identity);
    let old = OpenOptions::new().read(true).share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE).open(&store.data)?;
    let mut index_bytes = Vec::with_capacity(header.len() + snapshot.len() * INDEX_RECORD);
    index_bytes.extend_from_slice(&header);
    let mut buf: Vec<u8> = Vec::with_capacity(WRITE_GROUP_BYTES);
    buf.extend_from_slice(&header);
    let (mut buf_at, mut out_end) = (0u64, HEADER);
    let mut moved: Vec<u32> = Vec::with_capacity(snapshot.len());
    let mut record = Vec::new();
    let mut skipped_bad = 0u64;
    for (key, loc) in &snapshot {
        let len = loc.record_len();
        pace(len);
        if store.index.read().unwrap_or_else(|e| e.into_inner()).get(key) != Some(loc) {
            continue; // dropped or replaced meanwhile
        }
        record.resize(len as usize, 0);
        if read_all_at(&old, &mut record, loc.offset).is_err() || !record_checks(&record, loc, key, None) {
            skipped_bad += 1;
            continue;
        }
        if !buf.is_empty() && buf.len() + record.len() > WRITE_GROUP_BYTES {
            write_all_at(&data_next, &buf, buf_at)?;
            buf_at += buf.len() as u64;
            buf.clear();
        }
        buf.extend_from_slice(&record);
        let new = Loc { offset: out_end, slot: moved.len() as u32, ..*loc };
        index_bytes.extend_from_slice(&index_record(key, &new));
        moved.push(loc.slot);
        out_end += len;
    }
    if !buf.is_empty() {
        write_all_at(&data_next, &buf, buf_at)?;
    }
    write_all_at(&index_next, &index_bytes, 0)?;
    let anchor = index_bytes.get(HEADER as usize..HEADER as usize + INDEX_RECORD).map_or(0, anchor_of);
    let mut uses = Vec::with_capacity(USE_HEADER as usize + moved.len() * USE_RECORD);
    uses.extend_from_slice(&use_header(&lib.identity, lib.run_number(), super::hit_permille(), lib.hit_last, anchor));
    for &old_slot in &moved {
        uses.extend_from_slice(&lib.use_of(old_slot).encode());
    }
    write_all_at(&use_next, &uses, 0)?;
    for file in [&data_next, &index_next, &use_next] {
        file.sync_all()?;
    }
    let journal = Journal {
        identity: lib.identity,
        end,
        slots: slots as u32,
        data_len: out_end,
        index_len: index_bytes.len() as u64,
        use_len: uses.len() as u64,
        index_hash: *blake3::hash(&index_bytes).as_bytes(),
    };
    let tmp = dir.join(JOURNAL_TMP);
    {
        let file = OpenOptions::new().write(true).create(true).truncate(true).open(&tmp)?;
        write_all_at(&file, &journal.encode(), 0)?;
        file.sync_all()?;
    }
    let write_through = rename_durable(&tmp, &dir.join(JOURNAL))?;
    Ok(Compacted { records: moved.len() as u64, bytes: out_end - HEADER, skipped_bad, write_through })
}

/// What [`recover`] did at the start.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Recovered {
    /// No compaction was waiting.
    #[default]
    Nothing,
    /// Leftovers of a compaction that never finished were removed (the old files are whole).
    Discarded,
    /// A finished compaction was put in place, with `carried` entries stored after its
    /// snapshot; `dropped_tail`: more than [`TAIL_CARRY_MAX`] was stored after it.
    Swapped { carried: u64, dropped_tail: bool },
    /// The files are held by another process: tried again at the next start.
    Blocked,
    /// A rename failed after `data.bin` or `index.bin` (not both) was replaced: the two do not
    /// belong together, so the store must not open in this run (its writer would append to the
    /// new data under the old index and cut what the waiting index points to); the rest of
    /// the swap is tried at the next start.
    HalfSwapped,
}

/// Before the store opens any file: finishes a compaction an earlier run wrote (or removes
/// one that never finished). Every step can be killed and done again:
/// 1. no journal, or one that does not check: the `.next` files are removed (the old files
///    were never touched);
/// 2. a journal and all three `.next` files: they are cut to the journal's lengths (undoing
///    a half-done carry), checked against its hash, the old files' records stored after the
///    snapshot are carried over, and all is made durable;
/// 3. then each `.next` file still there replaces its file, in order; the journal goes last.
pub(super) fn recover(dir: &Path, identity: &[u8; 32]) -> Recovered {
    recover_with(dir, identity, TAIL_CARRY_MAX)
}

/// [`recover`] carrying at most `tail_max` bytes stored after the snapshot.
pub(super) fn recover_with(dir: &Path, identity: &[u8; 32], tail_max: u64) -> Recovered {
    let nexts = [DATA_NEXT, INDEX_NEXT, USE_NEXT].map(|n| dir.join(n));
    let journal = std::fs::read(dir.join(JOURNAL)).ok().and_then(|b| Journal::decode(&b)).filter(|j| j.identity == *identity);
    let discard = || {
        let mut any = false;
        for path in nexts.iter().cloned().chain([dir.join(JOURNAL), dir.join(JOURNAL_TMP)]) {
            if path.exists() {
                any = true;
                let _ = std::fs::remove_file(path);
            }
        }
        any
    };
    let Some(journal) = journal else {
        return if discard() { Recovered::Discarded } else { Recovered::Nothing };
    };
    let (mut carried, mut dropped_tail) = (0, false);
    if nexts.iter().all(|p| p.exists()) {
        match carry(dir, &journal, tail_max) {
            Ok((c, d)) => (carried, dropped_tail) = (c, d),
            Err(error) => {
                tracing::warn!(%error, "dstorage library: a finished compaction does not check; it is dropped");
                discard();
                return Recovered::Discarded;
            }
        }
    }
    let mut plain_renames = 0u32;
    // Which of data.bin and index.bin hold the compaction's files (a `.next` file gone: put
    // in place by this call or by an earlier start killed between the renames).
    let mut swapped = [!nexts[0].exists(), !nexts[1].exists()];
    for (i, (next, name)) in nexts.iter().zip(["data.bin", "index.bin", USE_FILE]).enumerate() {
        if !next.exists() {
            continue;
        }
        match rename_durable(next, &dir.join(name)) {
            Ok(write_through) => {
                plain_renames += u32::from(!write_through);
                if let Some(s) = swapped.get_mut(i) {
                    *s = true;
                }
            }
            Err(error) => {
                // Both or neither swapped: the store's two files belong together (an old
                // use.bin then reads neutral by its anchor); one alone: they do not.
                let half = swapped[0] != swapped[1];
                tracing::warn!(
                    %error,
                    half,
                    "dstorage library: a compaction cannot be put in place now; it is tried at the next start"
                );
                return if half { Recovered::HalfSwapped } else { Recovered::Blocked };
            }
        }
    }
    let _ = std::fs::remove_file(dir.join(JOURNAL));
    tracing::info!(carried, dropped_tail, plain_renames, "dstorage library: a compaction was put in place");
    Recovered::Swapped { carried, dropped_tail }
}

/// 901 for [`Recovered::HalfSwapped`] (the store stays shut this run; its 898 says failed).
pub(super) fn report_half_swap() {
    super::super::bb::library_upkeep(
        LibraryUpkeep { what: what::COMPACTED, ..LibraryUpkeep::default() },
        "applied_at_start=0; half_swapped=1; store_shut_this_run=1".into(),
    );
}

/// Step 2 of [`recover`]: the `.next` files cut to the journal, checked, the tail carried,
/// made durable. `(entries carried, tail dropped)`.
fn carry(dir: &Path, j: &Journal, tail_max: u64) -> std::io::Result<(u64, bool)> {
    let bad = |what: &str| std::io::Error::new(std::io::ErrorKind::InvalidData, what.to_string());
    let open_rw = |name: &str| OpenOptions::new().read(true).write(true).open(dir.join(name));
    let (data_next, index_next, use_next) = (open_rw(DATA_NEXT)?, open_rw(INDEX_NEXT)?, open_rw(USE_NEXT)?);
    for (file, len) in [(&data_next, j.data_len), (&index_next, j.index_len), (&use_next, j.use_len)] {
        if file.metadata()?.len() < len {
            return Err(bad("a new file is shorter than its journal says"));
        }
        file.set_len(len)?;
    }
    let mut index = vec![0u8; j.index_len as usize];
    read_all_at(&index_next, &mut index, 0)?;
    if *blake3::hash(&index).as_bytes() != j.index_hash {
        return Err(bad("the new index differs from its journal"));
    }
    let (mut carried, mut dropped) = (0u64, false);
    let open_old = |name: &str| OpenOptions::new().read(true).share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE).open(dir.join(name));
    if let (Ok(old_data), Ok(old_index)) = (open_old("data.bin"), open_old("index.bin")) {
        let header = file_header(&j.identity);
        let ours = |file: &File| {
            let mut found = [0u8; HEADER as usize];
            read_all_at(file, &mut found, 0).is_ok() && found == header
        };
        let tail_from = HEADER + u64::from(j.slots) * INDEX_RECORD as u64;
        let old_index_len = old_index.metadata()?.len();
        if ours(&old_data) && ours(&old_index) {
            if old_index_len > tail_from {
                let whole = ((old_index_len - tail_from) / INDEX_RECORD as u64) as usize;
                let mut tail = vec![0u8; whole * INDEX_RECORD];
                read_all_at(&old_index, &mut tail, tail_from)?;
                let old_data_len = old_data.metadata()?.len();
                let (mut data_at, mut out) = (j.data_len, Vec::new());
                let mut record = Vec::new();
                for r in tail.chunks_exact(INDEX_RECORD) {
                    let Some((key, loc)) = parse_index_record(r, 0) else { continue };
                    if loc.offset == TOMBSTONE {
                        out.extend_from_slice(r);
                        continue;
                    }
                    let len = loc.record_len();
                    if loc.offset < j.end || loc.offset.saturating_add(len) > old_data_len {
                        continue;
                    }
                    // The first TAIL_CARRY_MAX bytes stored after the snapshot are carried, and
                    // only the records past them dropped (review of waves 0-2: it was all or none).
                    if data_at - j.data_len + len > tail_max {
                        dropped = true;
                        continue;
                    }
                    record.resize(len as usize, 0);
                    if read_all_at(&old_data, &mut record, loc.offset).is_err() || !record_checks(&record, &loc, &key, None) {
                        continue;
                    }
                    write_all_at(&data_next, &record, data_at)?;
                    out.extend_from_slice(&index_record(&key, &Loc { offset: data_at, ..loc }));
                    data_at += len;
                    carried += 1;
                }
                write_all_at(&index_next, &out, j.index_len)?;
                index.extend_from_slice(&out);
            }
            // The uses learned after the snapshot, from the old use.bin (advisory: where it
            // cannot be read, the snapshot's uses stay).
            if let Err(error) = carry_uses(dir, j, &old_index, old_index_len, &index, &use_next) {
                tracing::debug!(%error, "dstorage library: the uses after a compaction's snapshot were not carried");
            }
        }
    }
    for file in [&data_next, &index_next, &use_next] {
        file.sync_all()?;
    }
    Ok((carried, dropped))
}

/// Brings into `use.next.bin` what the old `use.bin` learned after a compaction's snapshot
/// (later hits, and the entries carried from the tail), matched by key: the old record wins
/// where it is as new as the snapshot's or newer (review of waves 0-2: those uses were lost).
/// `new_index`: the whole new index, header and carried tail included.
fn carry_uses(dir: &Path, j: &Journal, old_index: &File, old_index_len: u64, new_index: &[u8], use_next: &File) -> std::io::Result<()> {
    let bad = |what: &str| std::io::Error::new(std::io::ErrorKind::InvalidData, what.to_string());
    let old_use = std::fs::read(dir.join(USE_FILE))?;
    let whole = (old_index_len.saturating_sub(HEADER) / INDEX_RECORD as u64) as usize;
    let mut old = vec![0u8; whole * INDEX_RECORD];
    read_all_at(old_index, &mut old, HEADER)?;
    let word = |b: &[u8], at: usize| u64::from_le_bytes(b.get(at..at + 8).and_then(|s| s.try_into().ok()).unwrap_or_default());
    if old_use.len() < USE_HEADER as usize
        || old_use[..16] != *USE_MAGIC
        || old_use[16..48] != j.identity
        || word(&old_use, 56) != old.get(..INDEX_RECORD).map_or(0, anchor_of)
    {
        return Err(bad("the old use.bin belongs to another index"));
    }
    // The old index's slot of each key (a later record wins; a tombstone removes it).
    let mut slot_of: std::collections::HashMap<Key, u32, BuildHasherDefault<KeyHasher>> = Default::default();
    for (slot, r) in old.chunks_exact(INDEX_RECORD).enumerate() {
        let Some((key, loc)) = parse_index_record(r, 0) else { continue };
        if loc.offset == TOMBSTONE {
            slot_of.remove(&key);
        } else {
            slot_of.insert(key, slot as u32);
        }
    }
    let record_at = |b: &[u8], slot: usize| -> Option<UseRecord> {
        let at = USE_HEADER as usize + slot * USE_RECORD;
        UseRecord::decode(b.get(at..at + USE_RECORD)?.try_into().ok()?)
    };
    let mut next = vec![0u8; j.use_len as usize];
    read_all_at(use_next, &mut next, 0)?;
    // The run counter and the hit ‰ of the later of the two.
    let run = |b: &[u8]| u32::from_le_bytes([b[48], b[49], b[50], b[51]]);
    if next.len() >= USE_HEADER as usize && run(&old_use) > run(&next) {
        next[48..56].copy_from_slice(&old_use[48..56]);
    }
    let records = new_index.len().saturating_sub(HEADER as usize) / INDEX_RECORD;
    next.resize(next.len().max(USE_HEADER as usize + records * USE_RECORD), 0);
    for (slot, r) in new_index[HEADER as usize..].chunks_exact(INDEX_RECORD).enumerate() {
        let Some((key, _)) = parse_index_record(r, 0) else { continue };
        let Some(was) = slot_of.get(&key).and_then(|&s| record_at(&old_use, s as usize)) else { continue };
        if record_at(&next, slot).is_none_or(|have| was.last_run >= have.last_run) {
            let at = USE_HEADER as usize + slot * USE_RECORD;
            next[at..at + USE_RECORD].copy_from_slice(&was.encode());
        }
    }
    write_all_at(use_next, &next, 0)
}

/// Removes the library's own files (another identity emptied the store).
pub(super) fn forget_files(dir: &Path) {
    for name in [USE_FILE, DATA_NEXT, INDEX_NEXT, USE_NEXT, JOURNAL, JOURNAL_TMP] {
        let _ = std::fs::remove_file(dir.join(name));
    }
}

// ---- the launcher's two files

/// The lines of `learning.txt` other parts add (`key`, value), counts only.
pub type StatusLines = Vec<(&'static str, String)>;

static STATUS_HOOKS: Mutex<Vec<fn(&mut StatusLines)>> = Mutex::new(Vec::new());

/// Adds a part's lines to `<cache>\learning.txt` (the area map's `areas`, A3; the tuning's
/// counts, B5): called each time the file is written, on the store's writer thread.
pub fn add_status_hook(hook: fn(&mut StatusLines)) {
    let mut hooks = STATUS_HOOKS.lock().unwrap_or_else(|e| e.into_inner());
    if !hooks.iter().any(|h| std::ptr::fn_addr_eq(*h, hook)) {
        hooks.push(hook);
    }
}

/// The card maker the status file names.
fn maker() -> &'static str {
    static MAKER: OnceLock<&'static str> = OnceLock::new();
    MAKER.get_or_init(|| {
        if cmac_gpu::hwinfo::amd_card() {
            return "amd";
        }
        match cmac_gpu::hwinfo::detect().vendor {
            cmac_gpu::hwinfo::Vendor::Nvidia => "nvidia",
            _ => "other",
        }
    })
}

/// `learning.txt`'s text (the launcher's `learning::parse` reads it; unknown keys ignored).
/// Pure.
pub(super) fn status_text(maker: &str, entries: u64, bytes: u64, cap: u64, extra: &StatusLines, written: &str) -> String {
    let mut text = format!(
        "version=1\nmaker={maker}\nlibrary=on\nlibrary_entries={entries}\nlibrary_bytes={bytes}\nlibrary_cap_bytes={cap}\n"
    );
    for (key, value) in extra {
        // One line each: a value never carries a line break.
        let value: String = value.chars().filter(|c| *c != '\n' && *c != '\r').collect();
        text.push_str(&format!("{key}={value}\n"));
    }
    text.push_str(&format!("written={written}\n"));
    text
}

/// One writer of the status file at a time (the writer's minute and the end of the run can
/// meet; review of waves 0-2): the counts are taken under it, so the last writer's are the
/// newest.
static STATUS_WRITE: Mutex<()> = Mutex::new(());

/// Writes `<cache>\learning.txt` (through a temporary file and a rename).
fn write_status(cache: &Path, store: &Store, lib: &Library) {
    let _one = STATUS_WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let entries = store.index.read().unwrap_or_else(|e| e.into_inner()).len() as u64;
    let mut extra = StatusLines::new();
    let hooks = STATUS_HOOKS.lock().unwrap_or_else(|e| e.into_inner()).clone();
    for hook in hooks {
        hook(&mut extra);
    }
    let text = status_text(maker(), entries, lib.live_bytes(), store.cap, &extra, &utc_stamp(std::time::SystemTime::now()));
    put_status(cache, &text);
}

/// `text` into `<cache>\learning.txt` through `learning.txt.tmp` (callers hold
/// [`STATUS_WRITE`]); whether it went in.
fn put_status(cache: &Path, text: &str) -> bool {
    let tmp = cache.join(format!("{STATUS_FILE}.tmp"));
    if std::fs::write(&tmp, text).and_then(|()| rename_durable(&tmp, &cache.join(STATUS_FILE))).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return false;
    }
    true
}

/// `2026-12-23T12:00:00Z`.
pub(super) fn utc_stamp(at: std::time::SystemTime) -> String {
    let secs = at.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let (days, rest) = (secs / 86_400, secs % 86_400);
    // Days to a civil date (H. Hinnant's algorithm).
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z", rest / 3600, rest / 60 % 60, rest % 60)
}

/// A marker's time in seconds since 1970: the launcher writes plain seconds; a stamp like
/// [`utc_stamp`]'s (`2026-12-23T12:00:00Z`, A5's design) is read too. Pure.
pub(super) fn parse_mark_time(word: &str) -> Option<u64> {
    if let Ok(secs) = word.parse::<u64>() {
        return Some(secs);
    }
    let b = word.as_bytes();
    if b.len() != 20 || b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || b[13] != b':' || b[16] != b':' || b[19] != b'Z' {
        return None;
    }
    let num = |r: std::ops::Range<usize>| word.get(r)?.parse::<i64>().ok();
    let (year, month, day) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (hour, minute, second) = (num(11..13)?, num(14..16)?, num(17..19)?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    // A civil date to days (H. Hinnant's algorithm, the inverse of `utc_stamp`'s).
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    u64::try_from(days * 86_400 + hour * 3600 + minute * 60 + second).ok()
}

/// The launcher's reset marker's lines as 905 events (`library <time> <bytes>`,
/// `tuning <time>`; anything else ignored), `now` in seconds since 1970: `age_days` is how
/// long before this start the reset was (0 for a time that cannot be read or lies ahead). Pure.
pub(super) fn parse_reset_marks(text: &str, now: u64) -> Vec<LearningReset> {
    text.lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let what = match words.next()? {
                "library" => RESET_LIBRARY,
                "tuning" => RESET_TUNING,
                _ => return None,
            };
            let age_days = words.next().and_then(parse_mark_time).map_or(0, |when| now.saturating_sub(when) / 86_400);
            let bytes = words.next().and_then(|b| b.parse::<u64>().ok()).unwrap_or(0);
            // `by` 1: the launcher's button (the only writer of the marker).
            Some(LearningReset { what, mib: bytes >> 20, age_days, by: 1 })
        })
        .collect()
}

/// Reads and removes `<cache>\learning-reset.txt` (A5's marker; the launcher deleted the
/// folder itself while no engine ran).
fn take_reset_marks(cache: &Path) -> Vec<LearningReset> {
    let path = cache.join(RESET_MARK);
    let Ok(text) = std::fs::read_to_string(&path) else { return Vec::new() };
    let _ = std::fs::remove_file(&path);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let marks = parse_reset_marks(&text, now);
    if !marks.is_empty() {
        tracing::info!(resets = marks.len(), "dstorage library: the launcher reset the learning since the last run");
    }
    marks
}

#[cfg(test)]
pub(super) mod test_access {
    //! What the store's tests look at inside the library.
    use super::*;

    pub(in super::super) fn use_record(lib: &Library, slot: u32) -> UseRecord {
        lib.use_of(slot)
    }

    pub(in super::super) fn thrash(lib: &Library) -> u64 {
        lib.thrash.load(Relaxed)
    }

    pub(in super::super) fn dead_bytes(lib: &Library) -> u64 {
        lib.dead_bytes.load(Relaxed)
    }

    pub(in super::super) fn header_run(lib: &Library) -> u32 {
        lib.header_run
    }

    pub(in super::super) fn journal_files(dir: &Path) -> [bool; 4] {
        [DATA_NEXT, INDEX_NEXT, USE_NEXT, JOURNAL].map(|n| dir.join(n).exists())
    }

    pub(in super::super) fn use_bin(dir: &Path) -> PathBuf {
        dir.join(USE_FILE)
    }

    pub(in super::super) fn set_sparse(file: &File) -> bool {
        super::set_sparse(file)
    }

    pub(in super::super) fn allocated(path: &Path) -> Option<u64> {
        super::allocated(path)
    }

    pub(in super::super) fn dirty_queued(lib: &Library) -> usize {
        lib.dirty.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    pub(in super::super) fn is_sparse(file: &File) -> bool {
        super::is_sparse(file)
    }

    /// One status write as the writer and the end of the run make it.
    pub(in super::super) fn put_status(cache: &Path, text: &str) -> bool {
        let _one = STATUS_WRITE.lock().unwrap_or_else(|e| e.into_inner());
        super::put_status(cache, text)
    }

    pub(in super::super) fn rename_one(dir: &Path) {
        let _ = std::fs::rename(dir.join(DATA_NEXT), dir.join("data.bin"));
    }
}
