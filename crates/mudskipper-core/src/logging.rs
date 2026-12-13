//! One tracing setup for every binary.
//!
//! Filter with `MUD_LOG` (falls back to `RUST_LOG`), e.g.
//! `MUD_LOG=mudskipper_loader=trace,info`. Debug and trace output exist
//! only in builds with the `diagnostics` feature; a plain release build
//! logs info and above whatever the filter asks for.

use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::filter::LevelFilter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

/// The most verbose level this build can log.
const CAP: LevelFilter = if cfg!(feature = "diagnostics") {
    LevelFilter::TRACE
} else {
    LevelFilter::INFO
};

pub fn init(default_level: &str) {
    let filter = std::env::var("MUD_LOG")
        .or_else(|_| std::env::var("RUST_LOG"))
        .ok()
        .and_then(|v| EnvFilter::try_new(v).ok())
        .unwrap_or_else(|| EnvFilter::new(default_level));
    use tracing_subscriber::fmt::writer::MakeWriterExt;
    let file = log_file();
    // (With the log file, stderr gets warnings and errors only: every line
    // went to both, formatted twice and written unbuffered on the thread that
    // logged it, 2026-12-12, the CPU sweep's C3; the file has them all.)
    let most = if file.is_some() { LevelFilter::WARN } else { LevelFilter::TRACE };
    let err_most = most.into_level().unwrap_or(LevelFilter::TRACE.into_level().expect("a level"));
    let _ = tracing_subscriber::registry()
        .with(CAP)
        .with(filter)
        .with(
            tracing_subscriber::fmt::layer()
                .with_target(true)
                .with_writer(std::io::stderr.with_max_level(err_most)),
        )
        .with(file.map(|file| {
            tracing_subscriber::fmt::layer()
                .with_target(true)
                .with_ansi(false)
                .with_writer(Queued::start(file))
        }))
        .try_init();
}

/// Lines sent to the log file's writer thread and not yet written and
/// flushed ([`drain`]).
static PENDING: AtomicUsize = AtomicUsize::new(0);

/// The log file's lines handed to a thread of its own, which writes them
/// buffered and flushes whenever none wait (2026-12-12): before, each line
/// was written unbuffered to the file under a lock by the thread that
/// logged it, a disk stall standing in a hot thread's way. Falls back to
/// writing on the calling thread if there is no such thread.
#[derive(Clone)]
struct Queued {
    to: std::sync::mpsc::Sender<Vec<u8>>,
}

impl Queued {
    fn start(file: std::fs::File) -> QueuedOr {
        let (to, from) = std::sync::mpsc::channel::<Vec<u8>>();
        let shared = std::sync::Arc::new(std::sync::Mutex::new(file));
        let theirs = shared.clone();
        let made = std::thread::Builder::new().name("mud-log".into()).spawn(move || {
            let Ok(file) = theirs.lock().map(|f| f.try_clone()) else { return };
            let Ok(file) = file else { return };
            let mut out = std::io::BufWriter::with_capacity(256 << 10, file);
            while let Ok(line) = from.recv() {
                let mut n = 1;
                let _ = out.write_all(&line);
                while let Ok(more) = from.try_recv() {
                    let _ = out.write_all(&more);
                    n += 1;
                }
                let _ = out.flush();
                PENDING.fetch_sub(n, Relaxed);
            }
        });
        match made {
            Ok(_) => QueuedOr::Queued(Queued { to }),
            Err(_) => QueuedOr::Direct(shared),
        }
    }
}

/// The file's writer: queued, or the file under a lock as before.
enum QueuedOr {
    Queued(Queued),
    Direct(std::sync::Arc<std::sync::Mutex<std::fs::File>>),
}

/// One line's writer ([`QueuedOr`]): `fmt` writes each event whole with one
/// `write_all`.
enum LineWriter<'a> {
    Queued(&'a Queued),
    Direct(std::sync::MutexGuard<'a, std::fs::File>),
    None,
}

impl Write for LineWriter<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            LineWriter::Queued(q) => {
                PENDING.fetch_add(1, Relaxed);
                if q.to.send(buf.to_vec()).is_err() {
                    PENDING.fetch_sub(1, Relaxed);
                }
                Ok(buf.len())
            }
            LineWriter::Direct(f) => f.write(buf),
            LineWriter::None => Ok(buf.len()),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            LineWriter::Direct(f) => f.flush(),
            _ => Ok(()),
        }
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for QueuedOr {
    type Writer = LineWriter<'a>;

    fn make_writer(&'a self) -> Self::Writer {
        match self {
            QueuedOr::Queued(q) => LineWriter::Queued(q),
            QueuedOr::Direct(f) => f.lock().map_or(LineWriter::None, LineWriter::Direct),
        }
    }
}

/// Waits up to `most` for the log file's queued lines to be written (before
/// `last_words` writes the process's end after them). Never allocates.
pub fn drain(most: std::time::Duration) {
    let began = std::time::Instant::now();
    while PENDING.load(Relaxed) > 0 && began.elapsed() < most {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

/// `MUD_LOG_FILE=<path>`: the same lines also go to that file (created
/// or truncated), so a run's numbers can be read afterwards. Logs carry game
/// data, so the path must be outside the repository (`policy`); a refused or
/// unopenable path is reported on stderr and the run goes on without it.
fn log_file() -> Option<std::fs::File> {
    let path = std::path::PathBuf::from(std::env::var_os("MUD_LOG_FILE")?);
    if let Err(e) = crate::policy::ensure_outside_repo(&path) {
        eprintln!("Mudskipper: MUD_LOG_FILE refused: {e}");
        return None;
    }
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        let _ = std::fs::create_dir_all(dir);
    }
    // Emptied, then written at its end: `last_words` appends to it through a
    // handle of its own, and a handle that writes at its own position would
    // write over those lines.
    std::fs::File::create(&path)
        .and_then(|_| std::fs::OpenOptions::new().append(true).open(&path))
        .map_err(|e| eprintln!("Mudskipper: MUD_LOG_FILE {}: {e}", path.display()))
        .ok()
}

#[cfg(test)]
mod tests {
    use super::{Queued, drain};
    use std::io::Write;
    use tracing_subscriber::fmt::MakeWriter;

    /// Lines handed to the writer thread all reach the file, in order, and
    /// `drain` waits for them.
    #[test]
    fn queued_lines_reach_the_file_in_order() {
        let dir = std::env::temp_dir().join(format!("mud-log-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("queued.log");
        let file = std::fs::File::create(&path).unwrap();
        let writer = Queued::start(file);
        for i in 0..500 {
            let mut w = writer.make_writer();
            w.write_all(format!("line {i}\n").as_bytes()).unwrap();
        }
        drain(std::time::Duration::from_secs(5));
        let text = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 500);
        assert!(lines.iter().enumerate().all(|(i, l)| *l == format!("line {i}")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
