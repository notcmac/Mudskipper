//! One file per host pipeline in place of the pipeline library
//! (`MUD_PIPELINE_BLOBS=1`, off by default; from larp's `pipeline/blobs.rs`,
//! cnf-amd 2026.12.05-amd-4.2, GPL-3.0-or-later).
//!
//! The library (`super::library`) is one object for every pipeline: its
//! file is mapped for the run, and a save writes all of it out again (0.26
//! to 1.5 GB, seconds, under its lock) every 20 s while pipelines are being
//! made. Here each pipeline's compiled form (`GetCachedBlob`, the driver's
//! own bytes) is a file of its own in `pipeline-blobs` beside the library,
//! named by the same hash of everything its description holds: a pipeline
//! made is written once, by a thread of its own below normal priority
//! (a temporary file renamed over, so a file is whole or absent), and the
//! next run creates it from those bytes (`CachedPSO`). The library is then
//! never opened, mapped or saved.
//!
//! The driver checks the bytes: a file of another driver or card is
//! refused by the creation, deleted, and the pipeline compiled and written
//! again. A pipeline that cannot take cached bytes (made from a stream of
//! subobjects) is compiled as without the library.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Mutex, OnceLock};

/// Whether pipelines are kept one to a file (`MUD_PIPELINE_BLOBS=1`).
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var_os("MUD_PIPELINE_BLOBS").is_some_and(|v| v == "1");
        if on {
            tracing::info!("host pipelines are kept one to a file (MUD_PIPELINE_BLOBS), not in the pipeline library");
        }
        on
    })
}

/// The folder of the files, beside the library.
const FOLDER: &str = "pipeline-blobs";

/// The most bytes waiting to be written: beyond them a pipeline is not
/// kept (it is made again by a later run).
const QUEUED_MAX: u64 = 256 << 20;

/// Pipelines created from their file; files refused by the driver;
/// written; not written (the queue full, an error).
pub(crate) static FROM_FILE: AtomicU64 = AtomicU64::new(0);
pub(crate) static REFUSED: AtomicU64 = AtomicU64::new(0);
pub(crate) static WRITTEN: AtomicU64 = AtomicU64::new(0);
pub(crate) static NOT_WRITTEN: AtomicU64 = AtomicU64::new(0);
static QUEUED: AtomicU64 = AtomicU64::new(0);

/// The file of pipeline `name` in `dir` (the library's folder).
pub(crate) fn path(dir: &Path, name: &str) -> PathBuf {
    dir.join(FOLDER).join(name).with_extension("bin")
}

/// The bytes kept for pipeline `name`, if any.
pub(crate) fn read(dir: &Path, name: &str) -> Option<Vec<u8>> {
    std::fs::read(path(dir, name)).ok().filter(|b| !b.is_empty())
}

/// The driver refused the bytes kept for `name`: they go.
pub(crate) fn refused(dir: &Path, name: &str) {
    REFUSED.fetch_add(1, Relaxed);
    let _ = std::fs::remove_file(path(dir, name));
}

/// Keeps `bytes` (a pipeline's cached blob) as `name`'s file, on the
/// writer's thread.
pub(crate) fn keep(dir: &Path, name: &str, bytes: Vec<u8>) {
    let len = bytes.len() as u64;
    if QUEUED.fetch_add(len, Relaxed) + len > QUEUED_MAX {
        QUEUED.fetch_sub(len, Relaxed);
        NOT_WRITTEN.fetch_add(1, Relaxed);
        return;
    }
    let sent = writer().is_some_and(|w| {
        w.lock().unwrap_or_else(|e| e.into_inner()).try_send((path(dir, name), bytes)).is_ok()
    });
    if !sent {
        QUEUED.fetch_sub(len, Relaxed);
        NOT_WRITTEN.fetch_add(1, Relaxed);
    }
}

type Job = (PathBuf, Vec<u8>);

fn writer() -> Option<&'static Mutex<SyncSender<Job>>> {
    static WRITER: OnceLock<Option<Mutex<SyncSender<Job>>>> = OnceLock::new();
    WRITER
        .get_or_init(|| {
            let (send, receive) = sync_channel::<Job>(4096);
            std::thread::Builder::new()
                .name("mudskipper-pipeline-blobs".into())
                .spawn(move || {
                    // (`MUD_CORE_RULES`: work ahead of need, on the slow cores.)
                    #[cfg(windows)]
                    crate::cores::ahead_of_need("mudskipper-pipeline-blobs");
                    write_all(receive)
                })
                .map_err(|e| tracing::warn!(error = %e, "pipeline files: no writer thread; none are kept"))
                .ok()
                .map(|_| Mutex::new(send))
        })
        .as_ref()
}

fn write_all(jobs: Receiver<Job>) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};
        // SAFETY: this thread's own priority.
        unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
    }
    for (path, bytes) in jobs {
        let len = bytes.len() as u64;
        match write_one(&path, &bytes) {
            Ok(()) => WRITTEN.fetch_add(1, Relaxed),
            Err(e) => {
                tracing::debug!(error = %e, file = %path.display(), "pipeline file not written");
                NOT_WRITTEN.fetch_add(1, Relaxed)
            }
        };
        QUEUED.fetch_sub(len, Relaxed);
    }
}

/// Writes `bytes` as `path`: a temporary file renamed over it, so that the
/// file is whole or absent. One already there is left (the same name holds
/// the same pipeline).
fn write_one(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if path.exists() {
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// The counts, for the library's line.
pub(crate) fn line() -> String {
    format!(
        "pipeline files (MUD_PIPELINE_BLOBS): {} created from their file, {} refused by the driver, {} written, {} not written",
        FROM_FILE.load(Relaxed),
        REFUSED.load(Relaxed),
        WRITTEN.load(Relaxed),
        NOT_WRITTEN.load(Relaxed)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_written_whole_once_and_read_back() {
        let dir = tempfile::tempdir().unwrap();
        let file = path(dir.path(), "abc");
        write_one(&file, b"first").unwrap();
        // The same name holds the same pipeline: kept as it is.
        write_one(&file, b"second").unwrap();
        assert_eq!(read(dir.path(), "abc").unwrap(), b"first");
        assert!(!file.with_extension("tmp").exists());
        refused(dir.path(), "abc");
        assert!(read(dir.path(), "abc").is_none());
    }

    #[test]
    fn kept_bytes_reach_their_file() {
        let dir = tempfile::tempdir().unwrap();
        keep(dir.path(), "def", vec![1, 2, 3]);
        let began = std::time::Instant::now();
        while read(dir.path(), "def").is_none() && began.elapsed().as_secs() < 10 {
            std::thread::yield_now();
        }
        assert_eq!(read(dir.path(), "def").unwrap(), [1, 2, 3]);
    }
}
