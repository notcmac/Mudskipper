//! 2026-12-23. The launcher's side of the learning library (System A) and the self-tuning
//! shaders (B, C1, C2), the learning plan's A5: where their files are, what the engine says of
//! them, their two resets, and "Tune my PC". Nothing here reads the library's own files (the
//! engine owns their formats): the engine writes a short status file of counts, [`STATUS_FILE`].
//!
//! No game data leaves the PC: the library and the area map stay in the cache folder; the
//! status file holds counts only; zip-logs never takes the library, `tuning.bin` or
//! `constlearn.bin` (the plan's rule 4).

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};

use crate::launcher::choices::Choices;

/// What the engine said at the end of its last run (`<cache>\learning.txt`), all counts.
/// (The writer is the engine's, A1 and B5's lanes: until it writes, the file is missing and
/// every line here says "nothing learned yet".)
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Status {
    pub library_entries: u64,
    pub library_bytes: u64,
    pub library_cap_bytes: u64,
    pub areas: u64,
    pub warm_hit_pct: Option<u8>,
    pub tune_done: u32,
    pub tune_hot: u32,
    pub tune_chosen: u32,
    pub tune_rejected: u32,
    pub const_programs: u32,
    pub trim_programs: u32,
    pub trim_kb: u64,
    /// A hash of the tuner's own choices (B5), for the preparation's mark.
    pub tuning_key: String,
    /// The card it was written on: `amd`, `nvidia` or `other`.
    pub maker: String,
}

/// The engine's status file in the cache folder.
pub(crate) const STATUS_FILE: &str = "learning.txt";
/// The reset marker: one line per reset, read and deleted by the engine at its next start
/// (black box event 905 `learning_reset`), so a report knows why the library was cold.
pub(crate) const RESET_MARK: &str = "learning-reset.txt";
/// The library's folder in the cache folder (the engine's `dstorage` store; A1's `use.bin` and
/// A3's `area.bin` live in it, so one removal resets all of it).
pub(crate) const LIBRARY_DIR: &str = "dstorage";
/// The tuner's saved choices (B5) in the cache folder.
pub(crate) const TUNING_FILE: &str = "tuning.bin";

/// Reads a status file: unknown keys and bad numbers are left out; a later version yields what
/// it can.
pub(crate) fn parse(text: &str) -> Status {
    let mut s = Status::default();
    for (k, v) in text.lines().filter_map(|l| l.split_once('=')) {
        let (k, v) = (k.trim(), v.trim());
        let n = || v.parse::<u64>().ok();
        let small = || v.parse::<u32>().ok();
        match k {
            "library_entries" => s.library_entries = n().unwrap_or(0),
            "library_bytes" => s.library_bytes = n().unwrap_or(0),
            "library_cap_bytes" => s.library_cap_bytes = n().unwrap_or(0),
            "areas" => s.areas = n().unwrap_or(0),
            "warm_hit_pct" => s.warm_hit_pct = v.parse::<u8>().ok().filter(|p| *p <= 100),
            "tune_done" => s.tune_done = small().unwrap_or(0),
            "tune_hot" => s.tune_hot = small().unwrap_or(0),
            "tune_chosen" => s.tune_chosen = small().unwrap_or(0),
            "tune_rejected" => s.tune_rejected = small().unwrap_or(0),
            "const_programs" => s.const_programs = small().unwrap_or(0),
            "trim_programs" => s.trim_programs = small().unwrap_or(0),
            "trim_kb" => s.trim_kb = n().unwrap_or(0),
            "tuning_key" if v.chars().all(|c| c.is_ascii_hexdigit()) => s.tuning_key = v.to_owned(),
            "maker" if matches!(v, "amd" | "nvidia" | "other") => s.maker = v.to_owned(),
            _ => {}
        }
    }
    s
}

/// `<cache>`: a `CMAC_CACHE_DIR` typed in Extra, else `home\cmac\cache` (as `cmac_env` hands it).
pub(crate) fn cache_dir(c: &Choices) -> Option<PathBuf> {
    cache_dir_in(c, crate::launcher::home().ok()?.as_path())
}

fn cache_dir_in(c: &Choices, home: &Path) -> Option<PathBuf> {
    Some(cache_folder(c, home).0)
}

/// Where the engine's cache folder came from, in the launcher's words (2026-12-27, the
/// cold-cache flights: the scene tool's `runner.log` says it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CacheFrom {
    /// A `CMAC_CACHE_DIR` typed in Extra.
    Typed,
    /// None typed: `home\cmac\cache`, `cmac_env`'s own.
    Default,
}

impl CacheFrom {
    pub(crate) fn word(self) -> &'static str {
        match self {
            CacheFrom::Typed => "typed",
            CacheFrom::Default => "default",
        }
    }
}

/// The cache folder Play's env holds for `c` under the launcher's `home`, and what named it:
/// a typed `CMAC_CACHE_DIR` (its spaces and quotes gone, as the engine reads it) when it is not
/// empty, else `home\cmac\cache`. A relative typed folder is taken under `home`, so the scene
/// tool, the drain and Play's engine (each started in its own folder) all name one folder.
/// Pure. Every reader of "the cache folder" goes through this (Play's env in `cmac_env`, the
/// scene tool's `--cache`, the drain's blob counts, the learning status).
pub(crate) fn cache_folder(c: &Choices, home: &Path) -> (PathBuf, CacheFrom) {
    let typed = super::typed(&c.extra).get("CMAC_CACHE_DIR").map(|v| v.trim().trim_matches('"').trim().to_owned());
    match typed.filter(|v| !v.is_empty()) {
        Some(v) => (home.join(v), CacheFrom::Typed),
        None => (home.join("cmac").join("cache"), CacheFrom::Default),
    }
}

/// The last status read, and when, for a few seconds (the Settings page asks at every paint).
static SEEN: Mutex<Option<(Instant, PathBuf, Option<Status>)>> = Mutex::new(None);
const KEEP: Duration = Duration::from_secs(5);

/// What the engine said last, for the cache folder of `c`; `None` where nothing was written.
pub(crate) fn status(c: &Choices) -> Option<Status> {
    let cache = cache_dir(c)?;
    let mut seen = SEEN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((at, dir, s)) = seen.as_ref()
        && at.elapsed() < KEEP
        && *dir == cache
    {
        return s.clone();
    }
    let s = std::fs::read_to_string(cache.join(STATUS_FILE)).ok().map(|t| parse(&t));
    *seen = Some((Instant::now(), cache, s.clone()));
    s
}

/// Forgets the status read last: after a run ends and after a reset.
pub(crate) fn forget() {
    *SEEN.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = None;
}

/// The bytes the library holds on disk now (its folder's files, one level and the next).
pub(crate) fn library_bytes(cache: &Path) -> u64 {
    fn of(dir: &Path, depth: u8) -> u64 {
        let Ok(all) = std::fs::read_dir(dir) else { return 0 };
        all.flatten()
            .map(|e| match e.metadata() {
                Ok(m) if m.is_file() => m.len(),
                Ok(m) if m.is_dir() && depth > 0 => of(&e.path(), depth - 1),
                _ => 0,
            })
            .sum()
    }
    of(&cache.join(LIBRARY_DIR), 1)
}

/// Whether the game (or a job, or a benchmark) runs now: no reset then, since the engine has
/// the library's files open and a half-removed store would be torn.
pub(crate) fn game_running() -> bool {
    crate::launcher::BUSY.load(Ordering::Acquire) || crate::launcher::benchmark::running().is_some() || RESETTING.load(Ordering::Acquire)
}

/// A library reset on its way (a 40-160 GB folder can take seconds).
static RESETTING: AtomicBool = AtomicBool::new(false);

/// Whether a library reset is on its way.
pub(crate) fn resetting() -> bool {
    RESETTING.load(Ordering::SeqCst)
}

/// For a start (`launcher::start`, its `BUSY` already set): waits until a library reset on its
/// way is done, so the game never opens a store being removed. [`reset_library_soon`] sets
/// `RESETTING` before it looks at `BUSY` and a start sets `BUSY` before it looks here (both
/// `SeqCst`): one of the two always sees the other. Review waves 0-2 (learning.rs:174).
pub(crate) fn wait_for_reset() {
    while resetting() {
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// One line of the reset marker.
fn mark(cache: &Path, line: &str) -> Result<()> {
    use std::io::Write;
    let to = cache.join(RESET_MARK);
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&to).with_context(|| format!("opening {}", to.display()))?;
    writeln!(f, "{line}").with_context(|| format!("writing {}", to.display()))
}

/// Seconds since 1970, for the marker (the engine reads the age from it).
fn now_s() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Removes the library (its whole folder: the store, `use.bin`, the area map), writes the
/// reset marker and returns the bytes freed. The prepared shaders (`pipelines`, `shaders`) and
/// the tuning are never touched.
pub(crate) fn reset_library(cache: &Path) -> Result<u64> {
    let held = library_bytes(cache);
    let dir = cache.join(LIBRARY_DIR);
    // (The marker is written even when the removal stops partway, files held open: the engine
    // then knows the store went cold rather than opening a torn one unannounced.)
    let removed = if dir.exists() { std::fs::remove_dir_all(&dir).with_context(|| format!("removing {}", dir.display())) } else { Ok(()) };
    mark(cache, &format!("library {} {held}", now_s()))?;
    removed?;
    forget();
    tracing::info!("learning: library reset, {} freed", gb(held));
    Ok(held)
}

/// [`reset_library`] on a thread of its own; false where the game or another reset runs.
pub(crate) fn reset_library_soon(cache: PathBuf) -> bool {
    if RESETTING.swap(true, Ordering::SeqCst) {
        return false;
    }
    // (After `RESETTING` is set: a start that set `BUSY` first is seen here, one after waits.)
    if crate::launcher::BUSY.load(Ordering::SeqCst) {
        RESETTING.store(false, Ordering::SeqCst);
        return false;
    }
    std::thread::spawn(move || {
        if let Err(e) = reset_library(&cache) {
            tracing::warn!("learning: library reset: {e:#}");
        }
        RESETTING.store(false, Ordering::SeqCst);
    });
    true
}

/// Removes the tuner's saved choices and writes the reset marker; a missing file is no error.
/// 2026-12-28 (to-do item 8): on an AMD card the engine's own files too, `cache\tuning\tuning.bin`
/// and its end note ([`TUNING_DIR`]: the engine keeps them there, so the reset removed nothing and
/// a tuning off after two bad ends stayed off). Another card: as before.
pub(crate) fn reset_tuning(cache: &Path) -> Result<()> {
    let amd = crate::launcher::pc::pc().card.as_ref().is_some_and(|(vendor, ..)| *vendor == AMD_VENDOR);
    reset_tuning_in(cache, amd)
}

fn reset_tuning_in(cache: &Path, amd: bool) -> Result<()> {
    let mut files = vec![cache.join(TUNING_FILE)];
    if amd {
        files.push(cache.join(TUNING_DIR).join(TUNING_FILE));
        files.push(cache.join(TUNING_DIR).join(RUN_NOTE));
    }
    for file in &files {
        match std::fs::remove_file(file) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e).with_context(|| format!("removing {}", file.display())),
        }
    }
    mark(cache, &format!("tuning {}", now_s()))?;
    forget();
    tracing::info!("learning: tuning reset");
    Ok(())
}

/// The tuner's note that a run is under way (the engine's `tune/live.rs`): its name, its first
/// bytes, and where after them the state is one byte. 1 is "at work", 3 "ended by the scene tool".
const RUN_NOTE: &str = "live.bin";
const RUN_NOTE_MAGIC: &[u8; 8] = b"CMACLIV1";
const AT_WORK: u8 = 1;
const ENDED_BY_TOOL: u8 = 3;

/// The engine's tuning folder in the cache folder (`apps/cmac` `run.rs`, `cache\tuning`): its
/// saved choices and its end note live there, not in the cache folder itself (2026-12-28).
pub(crate) const TUNING_DIR: &str = "tuning";
const AMD_VENDOR: u32 = 0x1002;

/// A flight was flown to its end and the scene tool ended the game itself. The tuner's note still
/// says "at work", which its next start takes for a crash, and two in a row turn the tuner off
/// (2026-12-26: so it was off from the third flight of "Tune my PC" on). So the note says who ended
/// it. Any other note stays as it is, a damaged one too. Whether it was changed. (`cache` is the
/// note's own folder here; [`flight_end_note`] takes the cache folder.)
pub(crate) fn ended_by_tool(cache: &Path) -> Result<bool> {
    Ok(rewrite_note(cache)? == NoteEnd::Rewritten)
}

/// What a flight's end did to the tuner's end note ([`flight_end_note`]), for the runner's log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NoteEnd {
    /// "At work" rewritten as "ended by the scene tool": the next start counts no bad end.
    Rewritten,
    /// No note: the tuning was not at work in the flight (off, or saved choices only).
    NoNote,
    /// A whole note in another state, left as it is (its state byte: 0 clean, 2 the card lost,
    /// 3 ended by the tool already).
    Left(u8),
    /// A torn or damaged note, left as it is (the engine takes it for an unclean end).
    Damaged,
}

impl NoteEnd {
    pub(crate) fn words(self) -> String {
        match self {
            NoteEnd::Rewritten => "ended by the scene tool (written)".to_owned(),
            NoteEnd::NoNote => "none (the tuning was not at work)".to_owned(),
            NoteEnd::Left(0) => "clean (left)".to_owned(),
            NoteEnd::Left(2) => "the card was lost (left)".to_owned(),
            NoteEnd::Left(ENDED_BY_TOOL) => "ended by the scene tool (already)".to_owned(),
            NoteEnd::Left(n) => format!("state {n} (left)"),
            NoteEnd::Damaged => "torn or damaged (left: counted unclean)".to_owned(),
        }
    }
}

/// 2026-12-28 (to-do item 8). [`ended_by_tool`] where the engine keeps its note: `cache` is the
/// flight's cache folder (the one the scene tool hands the engine as `--cache`), the note is in
/// its [`TUNING_DIR`]. Until today the launcher looked for it in `home\cmac\cache` itself, found
/// none, and every complete flight counted as a bad end ("2 bad ends in a row": the second
/// flight of "Tune my PC" ran with the tuning off).
pub(crate) fn flight_end_note(cache: &Path) -> Result<NoteEnd> {
    rewrite_note(&cache.join(TUNING_DIR))
}

/// The note in `dir` rewritten from "at work" to "ended by the scene tool"; anything else left.
fn rewrite_note(cache: &Path) -> Result<NoteEnd> {
    let file = cache.join(RUN_NOTE);
    let mut note = match std::fs::read(&file) {
        Ok(note) => note,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(NoteEnd::NoNote),
        Err(e) => return Err(e).with_context(|| format!("reading {}", file.display())),
    };
    let Some(end) = note.len().checked_sub(4).filter(|&end| end > RUN_NOTE_MAGIC.len()) else { return Ok(NoteEnd::Damaged) };
    let sum = |note: &[u8]| crate::ziplogs::crc32(&note[..end]).to_le_bytes();
    if !note.starts_with(RUN_NOTE_MAGIC) || note[end..] != sum(&note) {
        return Ok(NoteEnd::Damaged);
    }
    if note[RUN_NOTE_MAGIC.len()] != AT_WORK {
        return Ok(NoteEnd::Left(note[RUN_NOTE_MAGIC.len()]));
    }
    note[RUN_NOTE_MAGIC.len()] = ENDED_BY_TOOL;
    let sum = sum(&note);
    note[end..].copy_from_slice(&sum);
    // (Whole or not at all, as the engine writes it.)
    let new = cache.join("live.bin.new");
    std::fs::write(&new, &note).with_context(|| format!("writing {}", new.display()))?;
    std::fs::rename(&new, &file).with_context(|| format!("writing {}", file.display()))?;
    Ok(NoteEnd::Rewritten)
}

/// `18.4 GB`.
pub(crate) fn gb(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / f64::from(1u32 << 30))
}

/// The track "Tune my PC" flies, twice: the Benchmark page's first (`benchmark::tool::TRACKS`).
pub(crate) const TUNE_TRACK: usize = 0;
/// Its runs.
pub(crate) const TUNE_REPEATS: u32 = 2;
/// The switch "Tune my PC" starts the game with (the engine's `CMAC_TUNE=session`: tune every
/// hot program in turn, no fps measured). A series with it keeps its results apart
/// (`benchmark::Entry::how`, `tune <track>`).
pub(crate) const TUNE_SESSION: &str = "CMAC_TUNE=session";

/// About how long "Tune my PC" takes (min).
pub(crate) fn tune_minutes() -> u32 {
    TUNE_REPEATS * crate::launcher::benchmark::tool::minutes(TUNE_TRACK)
}

/// The black box's word for the launcher log (`cmac_env`): which learning parts this start
/// asks for, and why, one line.
pub(crate) fn launch_line(extra: &str, maker: crate::launcher::choices::Maker) -> String {
    use super::test_build::{self, ADAPTIVE, LEARNING};
    let adaptive = if test_build::adaptive_on(extra, Some(maker)) { "on" } else { "off" };
    let by = if super::typed(extra).contains_key(ADAPTIVE) { "chosen" } else { "card default" };
    let rows: Vec<String> = LEARNING
        .iter()
        .filter_map(|k| test_build::row(k))
        .map(|r| {
            let handed = test_build::handed(extra, r);
            let at = test_build::at(extra, r);
            format!("{}={}{}", r.key, r.values[at].0, if handed.is_empty() { "(rest)" } else { "(row)" })
        })
        .collect();
    // (The pixel tuning has no row: "Tune my PC" on a Radeon card turns it on in the engine,
    // 2026-12-24; a typed one is said as typed.)
    let draws = if test_build::session_takes_draws(extra, Some(maker)) {
        " · pixel tuning on (Tune my card)".to_owned()
    } else {
        super::typed(extra).get(test_build::TUNE_DRAWS).map(|v| format!(" · pixel tuning {v} (typed)")).unwrap_or_default()
    };
    format!("learning: adaptive {adaptive} ({by}) · card {maker:?} · {}{draws}", rows.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mud-learning-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp");
        dir
    }

    /// 2026-12-24: the launch line says when "Tune my PC" takes pixel programs (a Radeon card)
    /// and a typed switch as typed; normal play and another card say nothing of it.
    #[test]
    fn the_launch_line_says_the_pixel_tuning() {
        use crate::launcher::choices::Maker;
        assert!(launch_line(TUNE_SESSION, Maker::Amd).ends_with(" · pixel tuning on (Tune my card)"));
        assert!(!launch_line(TUNE_SESSION, Maker::NvidiaRtx).contains("pixel tuning"));
        assert!(!launch_line("", Maker::Amd).contains("pixel tuning"));
        assert!(launch_line(&format!("{TUNE_SESSION};CMAC_TUNE_DRAWS=0"), Maker::Amd).ends_with(" · pixel tuning 0 (typed)"));
    }

    #[test]
    fn a_status_file_is_read_and_what_is_wrong_left_out() {
        let full = "version=1\nmaker=amd\nlibrary=on\nlibrary_entries=47210\nlibrary_bytes=19757940736\nlibrary_cap_bytes=42949672960\nareas=312\nwarm_hit_pct=63\ntune_done=7\ntune_hot=24\ntune_chosen=3\ntune_rejected=2\nconst_programs=2\ntrim_programs=11\ntrim_kb=1408\ntuning_key=9f3a01c2\nwritten=2026-12-23T12:00:00Z\n";
        let s = parse(full);
        assert_eq!((s.library_entries, s.library_bytes, s.areas, s.warm_hit_pct), (47210, 19_757_940_736, 312, Some(63)));
        assert_eq!((s.tune_done, s.tune_hot, s.tune_chosen, s.tune_rejected), (7, 24, 3, 2));
        assert_eq!((s.const_programs, s.trim_programs, s.trim_kb, s.tuning_key.as_str(), s.maker.as_str()), (2, 11, 1408, "9f3a01c2", "amd"));
        assert_eq!(parse(""), Status::default());
        let bad = parse("garbage\nareas=many\nwarm_hit_pct=300\ntuning_key=not hex\nmaker=x\nversion=2\nfuture=1\ntune_done=4");
        assert_eq!(bad, Status { tune_done: 4, ..Status::default() });
    }

    #[test]
    fn a_library_reset_leaves_the_shaders_and_marks_it() {
        let cache = temp("lib");
        let lib = cache.join(LIBRARY_DIR);
        std::fs::create_dir_all(lib.join("sub")).expect("dir");
        for (name, n) in [("data.bin", 1000), ("index.bin", 24), ("use.bin", 8), ("area.bin", 16)] {
            std::fs::write(lib.join(name), vec![0u8; n]).expect("write");
        }
        std::fs::write(lib.join("sub").join("x.bin"), [0u8; 2]).expect("write");
        for kept in ["pipelines", "shaders"] {
            std::fs::create_dir_all(cache.join(kept)).expect("dir");
            std::fs::write(cache.join(kept).join("a.bin"), [1u8; 4]).expect("write");
        }
        std::fs::write(cache.join(TUNING_FILE), [2u8; 4]).expect("write");
        assert_eq!(library_bytes(&cache), 1050);
        assert_eq!(reset_library(&cache).expect("reset"), 1050);
        assert!(!lib.exists());
        assert!(cache.join("pipelines").join("a.bin").is_file() && cache.join("shaders").join("a.bin").is_file());
        assert!(cache.join(TUNING_FILE).is_file(), "the tuning is not the library's");
        let marks = std::fs::read_to_string(cache.join(RESET_MARK)).expect("mark");
        assert_eq!(marks.lines().count(), 1);
        assert!(marks.starts_with("library ") && marks.trim_end().ends_with(" 1050"));
        assert_eq!(reset_library(&cache).expect("again"), 0, "nothing there is no error");
        let _ = std::fs::remove_dir_all(&cache);
    }

    /// Review waves 0-2 (learning.rs:174): a removal that stops partway (a file held open) is an
    /// error, and the marker is written all the same.
    #[cfg(windows)]
    #[test]
    fn a_reset_stopped_partway_still_marks_it() {
        use std::os::windows::fs::OpenOptionsExt;
        let cache = temp("torn");
        let lib = cache.join(LIBRARY_DIR);
        std::fs::create_dir_all(&lib).expect("dir");
        std::fs::write(lib.join("data.bin"), [0u8; 10]).expect("write");
        let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(lib.join("data.bin")).expect("held");
        assert!(reset_library(&cache).is_err());
        let marks = std::fs::read_to_string(cache.join(RESET_MARK)).expect("mark");
        assert!(marks.starts_with("library ") && marks.trim_end().ends_with(" 10"), "{marks}");
        drop(held);
        let _ = std::fs::remove_dir_all(&cache);
    }

    /// Review waves 0-2 (learning.rs:174): a start waits for a reset on its way; a reset never
    /// starts while a start is on.
    #[test]
    fn a_start_and_a_reset_never_overlap() {
        let _one = RESET_TESTS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        RESETTING.store(true, Ordering::SeqCst);
        let t = Instant::now();
        let clear = std::thread::spawn(|| {
            std::thread::sleep(Duration::from_millis(120));
            RESETTING.store(false, Ordering::SeqCst);
        });
        wait_for_reset();
        assert!(t.elapsed() >= Duration::from_millis(100) && !resetting());
        clear.join().expect("thread");
        let busy = crate::launcher::BUSY.swap(true, Ordering::SeqCst);
        let refused = !reset_library_soon(temp("busy"));
        crate::launcher::BUSY.store(busy, Ordering::SeqCst);
        assert!(refused && !resetting(), "refused, and the flag let go");
    }

    /// The tests that touch `RESETTING`, one at a time.
    static RESET_TESTS: Mutex<()> = Mutex::new(());

    #[test]
    fn a_tuning_reset_removes_its_file_alone() {
        let cache = temp("tune");
        std::fs::write(cache.join(TUNING_FILE), [2u8; 4]).expect("write");
        std::fs::write(cache.join("constlearn.bin"), [3u8; 4]).expect("write");
        reset_tuning_in(&cache, false).expect("reset");
        assert!(!cache.join(TUNING_FILE).exists() && cache.join("constlearn.bin").is_file());
        reset_tuning_in(&cache, false).expect("a missing file is no error");
        let marks = std::fs::read_to_string(cache.join(RESET_MARK)).expect("mark");
        assert_eq!(marks.lines().filter(|l| l.starts_with("tuning ")).count(), 2);
        let _ = std::fs::remove_dir_all(&cache);
    }

    /// 2026-12-28 (to-do item 8): on an AMD card the reset removes the engine's own files in
    /// `cache\tuning` (its saved choices and end note); on another card they stay, as before.
    #[test]
    fn a_tuning_reset_on_amd_removes_the_engines_files() {
        let cache = temp("tune-amd");
        let dir = cache.join(TUNING_DIR);
        std::fs::create_dir_all(&dir).expect("dir");
        for name in [TUNING_FILE, RUN_NOTE, "progress.txt"] {
            std::fs::write(dir.join(name), [1u8; 4]).expect("write");
        }
        reset_tuning_in(&cache, false).expect("reset");
        assert!(dir.join(TUNING_FILE).is_file() && dir.join(RUN_NOTE).is_file(), "another card: as before");
        reset_tuning_in(&cache, true).expect("reset");
        assert!(!dir.join(TUNING_FILE).exists() && !dir.join(RUN_NOTE).exists());
        assert!(dir.join("progress.txt").is_file(), "only the two");
        let _ = std::fs::remove_dir_all(&cache);
    }

    /// A note as the engine writes it (`tune/live.rs`, `encode`), in state `state`.
    fn engine_note(state: u8) -> Vec<u8> {
        let mut n = RUN_NOTE_MAGIC.to_vec();
        n.push(state);
        n.extend_from_slice(&7u32.to_le_bytes());
        n.extend_from_slice(&4242u32.to_le_bytes());
        n.extend_from_slice(&1_798_000_000u64.to_le_bytes());
        n.push(1);
        n.push(2);
        n.extend_from_slice(&0x0123_4567_89ab_cdefu64.to_le_bytes());
        n.extend_from_slice(&9u64.to_le_bytes());
        let sum = crate::ziplogs::crc32(&n);
        n.extend_from_slice(&sum.to_le_bytes());
        n
    }

    /// 2026-12-28 (to-do item 8): a flight's end finds the note where the engine writes it, in the
    /// flight's cache folder's `tuning` folder (`apps/cmac` `run.rs`: `cache_dir.join("tuning")`),
    /// and says what it did.
    #[test]
    fn a_flights_end_finds_the_engines_note_in_its_tuning_folder() {
        let cache = temp("flight-note");
        assert_eq!(flight_end_note(&cache).expect("no folder is no error"), NoteEnd::NoNote);
        let dir = cache.join(TUNING_DIR);
        std::fs::create_dir_all(&dir).expect("dir");
        // (Where the launcher looked until today: a note there is not the engine's.)
        std::fs::write(cache.join(RUN_NOTE), engine_note(AT_WORK)).expect("write");
        assert_eq!(flight_end_note(&cache).expect("none"), NoteEnd::NoNote);
        assert_eq!(std::fs::read(cache.join(RUN_NOTE)).expect("read"), engine_note(AT_WORK), "not touched");
        let file = dir.join(RUN_NOTE);
        std::fs::write(&file, engine_note(AT_WORK)).expect("write");
        assert_eq!(flight_end_note(&cache).expect("changed"), NoteEnd::Rewritten);
        assert_eq!(std::fs::read(&file).expect("read"), engine_note(ENDED_BY_TOOL));
        assert_eq!(flight_end_note(&cache).expect("again"), NoteEnd::Left(ENDED_BY_TOOL));
        std::fs::write(&file, engine_note(0)).expect("write");
        assert_eq!(flight_end_note(&cache).expect("clean"), NoteEnd::Left(0));
        std::fs::write(&file, &engine_note(AT_WORK)[..9]).expect("write");
        assert_eq!(flight_end_note(&cache).expect("torn"), NoteEnd::Damaged);
        for e in [NoteEnd::Rewritten, NoteEnd::NoNote, NoteEnd::Left(0), NoteEnd::Left(2), NoteEnd::Left(3), NoteEnd::Left(9), NoteEnd::Damaged] {
            assert!(!e.words().is_empty());
        }
        assert_eq!(std::fs::read_dir(&dir).expect("folder").count(), 1, "nothing is left beside it");
        let _ = std::fs::remove_dir_all(&cache);
    }

    /// A note as the engine writes it (`tune/live.rs`, `encode`): only one that says "at work" is
    /// changed, in its state and its checksum alone.
    #[test]
    fn a_flight_the_tool_ended_is_no_crash() {
        let cache = temp("note");
        assert!(!ended_by_tool(&cache).expect("no note is no error"));
        let note = |state: u8| {
            let mut n = RUN_NOTE_MAGIC.to_vec();
            n.push(state);
            n.extend_from_slice(&7u32.to_le_bytes());
            n.extend_from_slice(&4242u32.to_le_bytes());
            n.extend_from_slice(&1_798_000_000u64.to_le_bytes());
            n.push(1);
            n.push(2);
            n.extend_from_slice(&0x0123_4567_89ab_cdefu64.to_le_bytes());
            n.extend_from_slice(&9u64.to_le_bytes());
            let sum = crate::ziplogs::crc32(&n);
            n.extend_from_slice(&sum.to_le_bytes());
            n
        };
        let file = cache.join(RUN_NOTE);
        std::fs::write(&file, note(AT_WORK)).expect("write");
        assert!(ended_by_tool(&cache).expect("changed"));
        assert_eq!(std::fs::read(&file).expect("read"), note(ENDED_BY_TOOL));
        // Clean, the card lost, said already, damaged, cut short: left alone.
        let mut damaged = note(AT_WORK);
        damaged[12] ^= 1;
        for other in [note(0), note(2), note(ENDED_BY_TOOL), damaged, note(AT_WORK)[..9].to_vec(), Vec::new()] {
            std::fs::write(&file, &other).expect("write");
            assert!(!ended_by_tool(&cache).expect("left alone"));
            assert_eq!(std::fs::read(&file).expect("read"), other);
        }
        assert_eq!(std::fs::read_dir(&cache).expect("folder").count(), 1, "nothing is left beside it");
        let _ = std::fs::remove_dir_all(&cache);
    }

    #[test]
    fn a_typed_cache_folder_wins() {
        let home = Path::new("C:\\home");
        let c = Choices::default();
        assert_eq!(cache_dir_in(&c, home), Some(home.join("cmac").join("cache")));
        let typed = Choices { extra: "CMAC_CACHE_DIR=D:\\elsewhere".to_owned(), ..Choices::default() };
        assert_eq!(cache_dir_in(&typed, home), Some(PathBuf::from("D:\\elsewhere")));
    }

    #[test]
    fn the_cache_folder_and_what_named_it() {
        let home = Path::new("C:\\home");
        let normal = (home.join("cmac").join("cache"), CacheFrom::Default);
        let with = |extra: &str| Choices { extra: extra.to_owned(), ..Choices::default() };
        assert_eq!(cache_folder(&Choices::default(), home), normal, "nothing typed: today's folder");
        assert_eq!(cache_folder(&with("CMAC_CACHE_DIR="), home), normal, "empty: as untyped");
        assert_eq!(cache_folder(&with("CMAC_CACHE_DIR=   "), home), normal, "spaces only: as untyped");
        assert_eq!(cache_folder(&with("CMAC_CACHE_DIR=\"\""), home), normal, "quotes only: as untyped");
        assert_eq!(
            cache_folder(&with("CMAC_CARD_TIMES=0; CMAC_CACHE_DIR=D:\\stagec\\cc-off-1"), home),
            (PathBuf::from("D:\\stagec\\cc-off-1"), CacheFrom::Typed)
        );
        assert_eq!(
            cache_folder(&with("cmac_cache_dir = \"D:\\my cache\" "), home),
            (PathBuf::from("D:\\my cache"), CacheFrom::Typed),
            "the engine's reading: spaces and quotes go"
        );
        assert_eq!(
            cache_folder(&with("CMAC_CACHE_DIR=cold"), home),
            (home.join("cold"), CacheFrom::Typed),
            "relative: under home, one folder for every reader"
        );
        assert_eq!(CacheFrom::Typed.word(), "typed");
        assert_eq!(CacheFrom::Default.word(), "default");
    }

    #[test]
    fn sizes_and_the_tune_time() {
        assert_eq!(gb(19_757_940_736), "18.4 GB");
        assert_eq!(gb(0), "0.0 GB");
        assert_eq!(tune_minutes(), 22, "2 x track 0 at 11 min");
    }
}
