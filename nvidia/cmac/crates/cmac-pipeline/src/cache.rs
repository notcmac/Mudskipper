use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result};

use crate::Converter;

/// Identifies one conversion result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CacheKey(blake3::Hash);

impl CacheKey {
    pub fn new(converter: &dyn Converter, input: &[u8]) -> Self {
        let mut h = blake3::Hasher::new();
        h.update(converter.id().as_bytes());
        h.update(&[0]);
        h.update(&converter.version().to_le_bytes());
        h.update(input);
        CacheKey(h.finalize())
    }

    pub fn to_hex(&self) -> String {
        self.0.to_hex().to_string()
    }
}

/// Content-addressed store under the user's cache directory.
#[derive(Debug, Clone)]
pub struct Cache {
    root: PathBuf,
}

impl Cache {
    /// Opens (creating) a cache at `root`. Refuses locations inside the repo.
    pub fn open(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        cmac_core::ensure_outside_repo(&root)?;
        std::fs::create_dir_all(&root).with_context(|| format!("creating {}", root.display()))?;
        Ok(Cache { root })
    }

    pub fn path_for(&self, key: &CacheKey) -> PathBuf {
        let hex = key.to_hex();
        self.root.join(&hex[..2]).join(&hex[2..])
    }

    /// Writes new entries without flushing each one to disk, from now on, in every cache of this
    /// process: AMD speed plan sc-barriers-20, set only on an AMD card with
    /// `CMAC_AMD_CACHE_NOSYNC` (`cmac-gpu` `amd_speed::cache_async::on_host`). Each entry written
    /// so gets a mark beside it (`<entry>.b3`: 8 bytes of its BLAKE3, then 8 of this process's
    /// session), checked when a later process finds it: an entry a power loss left zero-filled is
    /// made again instead of served. The entries' own bytes are today's, so no key moves.
    /// `report` is told the counts every 256 writes and on each failed check. Never called (every
    /// card but AMD's, and AMD's with the switch off): today's path, a flush before every publish
    /// and no mark.
    pub fn set_unsynced(report: fn(Unsynced)) {
        let _ = REPORT.set(report);
        UNSYNCED.store(true, Ordering::Release);
    }

    /// Whether [`Cache::set_unsynced`] was called in this process.
    pub fn unsynced() -> bool {
        UNSYNCED.load(Ordering::Acquire)
    }

    /// The counts of [`Cache::set_unsynced`]'s path so far (all zero while it is off).
    pub fn unsynced_counts() -> Unsynced {
        Unsynced {
            writes: UNSYNCED_WRITES.load(Ordering::Relaxed),
            verified: UNSYNCED_VERIFIED.load(Ordering::Relaxed),
            fails: UNSYNCED_FAILS.load(Ordering::Relaxed),
        }
    }

    /// Returns the cached output for `input`, converting it first if needed.
    pub fn get_or_convert(&self, converter: &dyn Converter, input: &[u8]) -> Result<PathBuf> {
        self.get_or_convert_as(converter, input, Self::unsynced())
    }

    /// [`Cache::get_or_convert`] with the write mode given: `unsynced` false is today's path.
    fn get_or_convert_as(&self, converter: &dyn Converter, input: &[u8], unsynced: bool) -> Result<PathBuf> {
        let usable = |path: &Path| if unsynced { usable_marked(path) } else { is_usable(path) };
        let looking = cmac_tracy::zone!("cache: look up");
        let key = CacheKey::new(converter, input);
        let path = self.path_for(&key);
        let found = usable(&path);
        drop(looking);
        if found {
            tracing::trace!(converter = converter.id(), key = %key.to_hex(), "cache: hit");
            return Ok(path);
        }
        // Skip the registry on hits; coalesce only concurrent misses for this path.
        let flight = Flight::new(&path);
        let _guard = flight.lock().lock().unwrap_or_else(|e| e.into_inner());
        if usable(&path) {
            return Ok(path.clone());
        }
        // A zero-length entry can only be torn: converter output is renamed
        // into place after a full write, and is never empty. Drop it so the
        // rename below publishes fresh output instead of the empty file
        // serving as a hit forever.
        if is_empty_file(&path) {
            let _ = std::fs::remove_file(&path);
        }
        let output = converter
            .convert(input)
            .with_context(|| format!("converter {} v{}", converter.id(), converter.version()))?;
        let _zone = cmac_tracy::zone!("cache: write");
        let dir = path.parent().expect("hashed path has a parent");
        std::fs::create_dir_all(dir)?;
        // sc-barriers-20 (AMD, `CMAC_AMD_CACHE_NOSYNC`): the mark goes in first, so an entry
        // published without a flush always has one. Where it cannot be written, today's flush.
        let unsynced = unsynced && publish_mark(dir, &path, &output);
        // Write-then-rename so readers never see partial output. A stale
        // `.tmp-*` leftover from a previously crashed process must not
        // poison the conversion: retry with a fresh name on AlreadyExists.
        let tmp;
        let mut file = loop {
            let candidate = tempfile_in(dir);
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&candidate)
            {
                Ok(file) => {
                    tmp = candidate;
                    break file;
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e.into()),
            }
        };
        // Sync before publishing so a crash cannot leave a renamed entry
        // whose contents never reached disk.
        let written = file
            .write_all(&output)
            .and_then(|()| if unsynced { Ok(()) } else { file.sync_all() });
        drop(file);
        let published = written.and_then(|()| std::fs::rename(&tmp, &path));
        if published.is_err() {
            let _ = std::fs::remove_file(&tmp);
            // A concurrent process may have published the same key while we
            // converted. If the destination now exists, treat it as a hit.
            if usable(&path) {
                return Ok(path.clone());
            }
        }
        published?;
        if unsynced {
            let writes = UNSYNCED_WRITES.fetch_add(1, Ordering::Relaxed) + 1;
            if writes.is_multiple_of(256) {
                report_unsynced();
            }
        }
        Ok(path.clone())
    }
}

/// [`Cache::set_unsynced`]'s counts: entries written without a flush, marked entries a later
/// process checked and found whole, and those it found damaged (removed, made again).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Unsynced {
    pub writes: u64,
    pub verified: u64,
    pub fails: u64,
}

static UNSYNCED: AtomicBool = AtomicBool::new(false);
static REPORT: OnceLock<fn(Unsynced)> = OnceLock::new();
static UNSYNCED_WRITES: AtomicU64 = AtomicU64::new(0);
static UNSYNCED_VERIFIED: AtomicU64 = AtomicU64::new(0);
static UNSYNCED_FAILS: AtomicU64 = AtomicU64::new(0);

/// How long after its write a checked entry keeps its mark: the system writes cached file data
/// out within seconds, and a check before that may read the system's copy, not the disk's.
const MARK_KEPT: Duration = Duration::from_secs(60);

fn report_unsynced() {
    if let Some(report) = REPORT.get() {
        report(Cache::unsynced_counts());
    }
}

fn mark_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().expect("hashed path has a name").to_os_string();
    name.push(".b3");
    path.with_file_name(name)
}

/// The first 8 bytes of `bytes`' BLAKE3.
fn checksum(bytes: &[u8]) -> [u8; 8] {
    let hash = blake3::hash(bytes);
    hash.as_bytes()[..8].try_into().expect("8 of 32 bytes")
}

/// This process's session: 8 bytes, never all zero (a zero-filled mark never passes for one).
fn session() -> [u8; 8] {
    static SESSION: OnceLock<[u8; 8]> = OnceLock::new();
    *SESSION.get_or_init(|| {
        let mut h = blake3::Hasher::new();
        h.update(&std::process::id().to_le_bytes());
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default();
        h.update(&now.as_nanos().to_le_bytes());
        let mut s: [u8; 8] = h.finalize().as_bytes()[..8].try_into().expect("8 of 32 bytes");
        s[0] |= 0x80;
        s
    })
}

/// The mark for `output`: its checksum, then this session.
fn mark_of(output: &[u8]) -> [u8; 16] {
    let mut mark = [0; 16];
    mark[..8].copy_from_slice(&checksum(output));
    mark[8..].copy_from_slice(&session());
    mark
}

/// Writes `entry`'s mark for `output` (write-then-rename, no flush). `false` where it could not.
fn publish_mark(dir: &Path, entry: &Path, output: &[u8]) -> bool {
    let tmp = loop {
        let candidate = tempfile_in(dir);
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&candidate) {
            Ok(mut file) => {
                let written = file.write_all(&mark_of(output));
                drop(file);
                if written.is_err() {
                    let _ = std::fs::remove_file(&candidate);
                    return false;
                }
                break candidate;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => return false,
        }
    };
    let moved = std::fs::rename(&tmp, mark_path(entry)).is_ok();
    if !moved {
        let _ = std::fs::remove_file(&tmp);
    }
    moved
}

/// What a look at an entry's mark found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Check {
    /// No mark: flushed when written, or checked before.
    Unmarked,
    /// Marked by this process: its bytes are in the system's cache whatever the disk holds.
    Ours,
    /// Its bytes match the mark.
    Whole,
    /// They do not, or the mark is damaged: a write a power loss cut short.
    Damaged,
    /// The mark could not be read (not missing): left for the next look.
    Unknown,
}

fn check_marked(path: &Path) -> Check {
    let mark = match std::fs::read(mark_path(path)) {
        Ok(mark) => mark,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Check::Unmarked,
        Err(_) => return Check::Unknown,
    };
    if mark.len() == 16 && mark[8..] == session() {
        return Check::Ours;
    }
    let whole = mark.len() == 16 && std::fs::read(path).is_ok_and(|bytes| checksum(&bytes)[..] == mark[..8]);
    if whole { Check::Whole } else { Check::Damaged }
}

/// [`is_usable`] on [`Cache::set_unsynced`]'s path: and, where the entry is marked, whole. A
/// damaged entry is removed with its mark; a whole one written long enough ago loses its mark,
/// so it is not read twice again.
fn usable_marked(path: &Path) -> bool {
    if !is_usable(path) {
        return false;
    }
    match check_marked(path) {
        Check::Unmarked | Check::Ours => true,
        Check::Unknown => false,
        Check::Whole => {
            UNSYNCED_VERIFIED.fetch_add(1, Ordering::Relaxed);
            let old = std::fs::metadata(path)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|age| age >= MARK_KEPT);
            if old {
                let _ = std::fs::remove_file(mark_path(path));
            }
            true
        }
        Check::Damaged => {
            UNSYNCED_FAILS.fetch_add(1, Ordering::Relaxed);
            let _ = std::fs::remove_file(path);
            let _ = std::fs::remove_file(mark_path(path));
            tracing::debug!(path = %path.display(), "cache: an entry written without a flush is damaged, made again");
            report_unsynced();
            false
        }
    }
}

/// Whether `path` holds usable cache output: an existing non-empty file.
/// A zero-length file is torn output (entries are published by renaming a
/// fully written temp file, and converter output is never empty), so it
/// must not satisfy a hit.
fn is_usable(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() > 0)
}

fn is_empty_file(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() == 0)
}

type FlightMap = HashMap<PathBuf, Arc<Mutex<()>>>;

fn flights() -> &'static Mutex<FlightMap> {
    static FLIGHTS: OnceLock<Mutex<FlightMap>> = OnceLock::new();
    FLIGHTS.get_or_init(Mutex::default)
}

struct Flight<'a> {
    path: &'a Path,
    lock: Option<Arc<Mutex<()>>>,
}

impl<'a> Flight<'a> {
    fn new(path: &'a Path) -> Self {
        let mut active = flights().lock().unwrap_or_else(|e| e.into_inner());
        let lock = match active.get(path) {
            Some(lock) => Arc::clone(lock),
            None => Arc::clone(active.entry(path.to_path_buf()).or_default()),
        };
        Self {
            path,
            lock: Some(lock),
        }
    }

    fn lock(&self) -> &Mutex<()> {
        self.lock.as_deref().expect("live flight")
    }
}

impl Drop for Flight<'_> {
    fn drop(&mut self) {
        let mut active = flights().lock().unwrap_or_else(|e| e.into_inner());
        // Release our Arc under the registry lock, otherwise two departing callers
        // could both see a remaining caller and neither remove the entry.
        drop(self.lock.take());
        if active
            .get(self.path)
            .is_some_and(|lock| Arc::strong_count(lock) == 1)
        {
            active.remove(self.path);
        }
    }
}

static TMP_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn tempfile_in(dir: &Path) -> PathBuf {
    let n = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    dir.join(format!(".tmp-{}-{n}", std::process::id()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Barrier, Condvar};
    use std::time::Duration;

    struct TestDir(Cache);

    impl TestDir {
        fn new() -> Self {
            let root = tempfile_in(&std::env::temp_dir());
            std::fs::create_dir(&root).unwrap();
            Self(Cache { root })
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0.root);
        }
    }

    struct TestConverter<F>(F);

    impl<F: Fn(&[u8]) -> Result<Vec<u8>> + Send + Sync> Converter for TestConverter<F> {
        fn id(&self) -> &'static str {
            "test.cache"
        }
        fn version(&self) -> u32 {
            1
        }
        fn convert(&self, input: &[u8]) -> Result<Vec<u8>> {
            (self.0)(input)
        }
    }

    #[test]
    fn one_cold_conversion_for_concurrent_requests() {
        const WORKERS: usize = 16;
        let dir = TestDir::new();
        let cache = &dir.0;
        let start = Barrier::new(WORKERS);
        let calls = AtomicUsize::new(0);
        let converter = TestConverter(|input: &[u8]| {
            calls.fetch_add(1, Ordering::Relaxed);
            std::thread::sleep(Duration::from_millis(50));
            Ok(input.iter().rev().copied().collect())
        });
        std::thread::scope(|scope| {
            for _ in 0..WORKERS {
                let (start, converter) = (&start, &converter);
                scope.spawn(move || {
                    start.wait();
                    let path = cache.get_or_convert(converter, b"test").unwrap();
                    assert_eq!(std::fs::read(path).unwrap(), b"tset");
                });
            }
        });
        let warm = cache.get_or_convert(&converter, b"test").unwrap();
        assert_eq!(std::fs::read(&warm).unwrap(), b"tset");
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        assert!(!flights().lock().unwrap().contains_key(&warm));
    }

    #[test]
    fn different_keys_can_convert_in_parallel() {
        let dir = TestDir::new();
        let cache = &dir.0;
        let entered = (Mutex::new(0usize), Condvar::new());
        let converter = TestConverter(|input: &[u8]| {
            let (count, ready) = &entered;
            let mut count = count.lock().unwrap();
            *count += 1;
            ready.notify_all();
            let (_count, deadline) = ready
                .wait_timeout_while(count, Duration::from_secs(3), |n| *n < 2)
                .unwrap();
            assert!(!deadline.timed_out(), "independent keys were serialized");
            Ok(input.to_vec())
        });
        std::thread::scope(|scope| {
            for input in [b"one", b"two"] {
                let converter = &converter;
                scope.spawn(move || {
                    let path = cache.get_or_convert(converter, input).unwrap();
                    assert_eq!(std::fs::read(path).unwrap(), input);
                });
            }
        });
    }

    struct KeyHelper;

    impl Converter for KeyHelper {
        fn id(&self) -> &'static str {
            "test.cache"
        }
        fn version(&self) -> u32 {
            1
        }
        fn convert(&self, _input: &[u8]) -> Result<Vec<u8>> {
            unreachable!("KeyHelper only computes cache keys")
        }
    }

    #[test]
    fn concurrent_publisher_final_file_is_accepted() {
        let dir = TestDir::new();
        let cache = &dir.0;
        let published = b"published-by-concurrent-process".to_vec();
        let published_for_closure = published.clone();
        // Stands in for a concurrent process that published the same key and
        // still holds the file open without sharing, so our rename cannot
        // replace it and fails even though the destination exists.
        let holder: Arc<Mutex<Option<std::fs::File>>> = Arc::new(Mutex::new(None));
        #[cfg(windows)]
        let holder_for_closure = Arc::clone(&holder);
        let converter = TestConverter(move |input: &[u8]| {
            let key = CacheKey::new(&KeyHelper, input);
            let dest = cache.path_for(&key);
            std::fs::create_dir_all(dest.parent().expect("hashed path has a parent")).unwrap();
            std::fs::write(&dest, &published_for_closure).unwrap();
            // Compile-time gate: `std::os::windows` does not exist on other
            // targets, so a runtime `cfg!(windows)` would not compile there.
            #[cfg(windows)]
            {
                use std::os::windows::fs::OpenOptionsExt;
                let file = std::fs::OpenOptions::new()
                    .write(true)
                    .share_mode(0)
                    .open(&dest)
                    .unwrap();
                *holder_for_closure.lock().unwrap() = Some(file);
            }
            Ok(published_for_closure.clone())
        });
        let path = cache.get_or_convert(&converter, b"race").unwrap();
        drop(holder.lock().unwrap().take());
        assert_eq!(std::fs::read(&path).unwrap(), published);
    }

    #[test]
    fn stale_tmp_file_does_not_poison_conversion() {
        let dir = TestDir::new();
        let cache = &dir.0;
        let converter = TestConverter(|input: &[u8]| Ok(input.to_vec()));
        let key = CacheKey::new(&converter, b"stale-tmp");
        let path = cache.path_for(&key);
        let out_dir = path.parent().unwrap();
        std::fs::create_dir_all(out_dir).unwrap();
        // Occupy the next batch of temp names this process would generate so
        // the write path is guaranteed to hit a stale `.tmp-*` file.
        let base = TMP_COUNTER.load(Ordering::Relaxed);
        for i in base..base + 64 {
            let stale = out_dir.join(format!(".tmp-{}-{i}", std::process::id()));
            std::fs::write(&stale, b"junk").unwrap();
        }
        let published = cache
            .get_or_convert(&converter, b"stale-tmp")
            .expect("stale .tmp file must not fail the conversion");
        assert_eq!(std::fs::read(&published).unwrap(), b"stale-tmp");
    }

    #[test]
    fn failed_conversion_can_be_retried() {
        let dir = TestDir::new();
        let calls = AtomicUsize::new(0);
        let converter = TestConverter(|input: &[u8]| {
            anyhow::ensure!(calls.fetch_add(1, Ordering::Relaxed) != 0, "first attempt");
            Ok(input.to_vec())
        });
        assert!(dir.0.get_or_convert(&converter, b"retry").is_err());
        let path = dir.0.get_or_convert(&converter, b"retry").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"retry");
        assert!(!flights().lock().unwrap().contains_key(&path));
    }

    #[test]
    fn zero_length_entry_is_reconverted() {
        let dir = TestDir::new();
        let cache = &dir.0;
        let calls = AtomicUsize::new(0);
        let converter = TestConverter(|input: &[u8]| {
            calls.fetch_add(1, Ordering::Relaxed);
            Ok(input.iter().rev().copied().collect())
        });
        let key = CacheKey::new(&converter, b"torn");
        let path = cache.path_for(&key);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"").unwrap();
        let published = cache.get_or_convert(&converter, b"torn").unwrap();
        assert_eq!(std::fs::read(&published).unwrap(), b"nrot");
        assert_eq!(
            calls.load(Ordering::Relaxed),
            1,
            "empty entry must reconvert"
        );
        // The repaired entry now hits without reconverting again.
        let warm = cache.get_or_convert(&converter, b"torn").unwrap();
        assert_eq!(std::fs::read(&warm).unwrap(), b"nrot");
        assert_eq!(calls.load(Ordering::Relaxed), 1);
    }

    // sc-barriers-20 (`CMAC_AMD_CACHE_NOSYNC`): these call `get_or_convert_as` with the mode
    // given, so they never set the process-wide switch the other tests run under.

    /// Stands in for a mark another process wrote: the same checksum, a session not ours.
    fn as_other_session(path: &Path) {
        let mark_file = mark_path(path);
        let mut mark = std::fs::read(&mark_file).unwrap();
        assert_eq!(mark.len(), 16);
        mark[8..].copy_from_slice(&[0x80, 1, 2, 3, 4, 5, 6, 7]);
        assert_ne!(mark[8..], session());
        std::fs::write(&mark_file, &mark).unwrap();
    }

    fn written_long_ago(path: &Path) {
        let file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
        file.set_modified(SystemTime::now() - MARK_KEPT - Duration::from_secs(5)).unwrap();
    }

    #[test]
    fn off_path_is_todays_no_mark_and_the_same_bytes_as_unsynced() {
        assert!(!Cache::unsynced(), "nothing in the tests turns the switch on");
        let off = TestDir::new();
        let on = TestDir::new();
        let converter = TestConverter(|input: &[u8]| Ok(input.iter().rev().copied().collect()));
        let a = off.0.get_or_convert(&converter, b"same bytes").unwrap();
        let b = on.0.get_or_convert_as(&converter, b"same bytes", true).unwrap();
        assert_eq!(std::fs::read(&a).unwrap(), std::fs::read(&b).unwrap());
        assert_eq!(a.strip_prefix(&off.0.root).unwrap(), b.strip_prefix(&on.0.root).unwrap(), "no key moved");
        assert!(!mark_path(&a).exists(), "the off path writes no mark");
        let mark = std::fs::read(mark_path(&b)).unwrap();
        assert_eq!(mark[..], mark_of(b"setyb emas")[..]);
        // Nothing but the entry and its mark is left in the folder.
        let names: Vec<_> = std::fs::read_dir(b.parent().unwrap()).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(names.len(), 2, "{names:?}");
    }

    #[test]
    fn a_zeroed_unsynced_entry_is_rejected_and_made_again() {
        let dir = TestDir::new();
        let calls = AtomicUsize::new(0);
        let converter = TestConverter(|input: &[u8]| {
            calls.fetch_add(1, Ordering::Relaxed);
            Ok(input.iter().rev().copied().collect())
        });
        let path = dir.0.get_or_convert_as(&converter, b"zeroed", true).unwrap();
        // A power loss after the rename, before the data reached the disk: the same length, zeros.
        std::fs::write(&path, [0u8; 6]).unwrap();
        as_other_session(&path);
        let again = dir.0.get_or_convert_as(&converter, b"zeroed", true).unwrap();
        assert_eq!(std::fs::read(&again).unwrap(), b"deorez");
        assert_eq!(calls.load(Ordering::Relaxed), 2, "the zeroed entry must be made again");
        // And the off path, which has no mark to look at, serves what is there (today's).
        std::fs::write(&path, [0u8; 6]).unwrap();
        as_other_session(&path);
        let off = dir.0.get_or_convert_as(&converter, b"zeroed", false).unwrap();
        assert_eq!(std::fs::read(&off).unwrap(), [0u8; 6]);
        assert_eq!(calls.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn a_damaged_mark_rejects_the_entry() {
        let dir = TestDir::new();
        let calls = AtomicUsize::new(0);
        let converter = TestConverter(|input: &[u8]| {
            calls.fetch_add(1, Ordering::Relaxed);
            Ok(input.to_vec())
        });
        let path = dir.0.get_or_convert_as(&converter, b"mark", true).unwrap();
        std::fs::write(mark_path(&path), [0u8; 16]).unwrap();
        dir.0.get_or_convert_as(&converter, b"mark", true).unwrap();
        assert_eq!(calls.load(Ordering::Relaxed), 2);
        assert_eq!(check_marked(&path), Check::Ours, "made again, with a fresh mark");
    }

    #[test]
    fn a_whole_entry_from_another_session_is_served_and_unmarked_once_old() {
        let dir = TestDir::new();
        let calls = AtomicUsize::new(0);
        let converter = TestConverter(|input: &[u8]| {
            calls.fetch_add(1, Ordering::Relaxed);
            Ok(input.to_vec())
        });
        let path = dir.0.get_or_convert_as(&converter, b"whole", true).unwrap();
        assert_eq!(check_marked(&path), Check::Ours);
        as_other_session(&path);
        assert_eq!(check_marked(&path), Check::Whole);
        // Just written: served, the mark kept (the disk may not hold it yet).
        dir.0.get_or_convert_as(&converter, b"whole", true).unwrap();
        assert!(mark_path(&path).exists());
        // Written long ago: served, and the mark goes, so it is not read twice again.
        written_long_ago(&path);
        let served = dir.0.get_or_convert_as(&converter, b"whole", true).unwrap();
        assert_eq!(std::fs::read(&served).unwrap(), b"whole");
        assert!(!mark_path(&path).exists());
        assert_eq!(check_marked(&path), Check::Unmarked);
        assert_eq!(calls.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn the_session_is_never_zero() {
        assert_ne!(session(), [0; 8]);
        assert_eq!(session()[0] & 0x80, 0x80);
    }
}
