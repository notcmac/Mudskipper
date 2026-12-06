//! The live recording, as Mudskipper's F2 (`mudskipper_gpu::overlay::record`,
//! written fresh for larp): the performance numbers
//! ([`super::perf::Numbers`]) a line a second, a line for each frame's time,
//! for each hitch (a frame at least [`HITCH_MS`] long and [`HITCH_TIMES`] the
//! typical, with the pipelines being made at that moment) and for each mark
//! (F4: "something happened here"), in a text file of its own in
//! `%LOCALAPPDATA%\mudskipper\recordings`, from F2 to F2 (or the settings
//! menu's Tools tab), and a summary at the end. The lines go to a writer
//! thread of the recording's own: the present only hands them over, and
//! each is on disk within a moment.

use std::collections::VecDeque;
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::time::Instant;

use super::perf::{self, Numbers};

/// A frame this long or more, and [`HITCH_TIMES`] the typical, is a hitch.
const HITCH_MS: f32 = 50.0;
const HITCH_TIMES: f32 = 2.5;
/// The frames whose middle time is the typical.
const TYPICAL_OF: usize = 90;

static ON: AtomicBool = AtomicBool::new(false);

struct Recording {
    started: Instant,
    path: PathBuf,
    lines: Sender<String>,
    /// Every frame's time so far, in milliseconds, for the summary.
    times: Vec<f32>,
    /// The last frames' times, for what is typical.
    recent: VecDeque<f32>,
    hitches: u32,
    marks: u32,
    last_line: Option<Instant>,
}

static NOW: Mutex<Option<Recording>> = Mutex::new(None);
/// The last recording's file and its summary, for the menu.
static LAST: Mutex<Option<(PathBuf, String)>> = Mutex::new(None);

fn now() -> std::sync::MutexGuard<'static, Option<Recording>> {
    NOW.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether a recording runs.
pub fn recording() -> bool {
    ON.load(Ordering::Acquire)
}

/// Starts a recording, or stops the one running (F2).
pub fn toggle() {
    if recording() { stop() } else { start() }
}

/// The folder the recordings go to.
pub fn folder() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA").map_or_else(std::env::temp_dir, PathBuf::from);
    base.join("mudskipper").join("recordings")
}

/// Seconds since the recording started, while one runs.
pub fn seconds() -> Option<u64> {
    now().as_ref().map(|r| r.started.elapsed().as_secs())
}

/// The marks and hitches of the recording running.
pub fn counts() -> Option<(u32, u32)> {
    now().as_ref().map(|r| (r.marks, r.hitches))
}

/// The last recording's file and summary, once one has ended.
pub fn last() -> Option<(PathBuf, String)> {
    LAST.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// "mm:ss", or "h:mm:ss" from an hour on.
pub fn clock_of(seconds: u64) -> String {
    let (h, m, s) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m:02}:{s:02}") }
}

/// The local time: (date as yyyymmdd-hhmmss for a file name, hh:mm:ss.mmm).
fn local_time() -> (String, String) {
    // SAFETY: a structure to fill.
    let t = unsafe {
        let mut t = std::mem::zeroed::<windows_sys::Win32::Foundation::SYSTEMTIME>();
        windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut t);
        t
    };
    (
        format!("{:04}{:02}{:02}-{:02}{:02}{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond),
        format!("{:02}:{:02}:{:02}.{:03}", t.wHour, t.wMinute, t.wSecond, t.wMilliseconds),
    )
}

fn start() {
    let mut held = now();
    if held.is_some() {
        return;
    }
    let (stamp, clock) = local_time();
    let dir = folder();
    let path = dir.join(format!("larp-{stamp}.txt"));
    let (lines, taken) = channel::<String>();
    let file_path = path.clone();
    let spawned = std::thread::Builder::new().name("larp: F2 recording".into()).spawn(move || {
        let file = std::fs::create_dir_all(&dir).and_then(|()| std::fs::File::create(&file_path));
        let mut out = match file {
            Ok(f) => std::io::BufWriter::new(f),
            Err(e) => {
                tracing::warn!("recording: {} not made ({e})", file_path.display());
                return;
            }
        };
        while let Ok(line) = taken.recv() {
            let _ = out.write_all(line.as_bytes());
            for more in taken.try_iter() {
                let _ = out.write_all(more.as_bytes());
            }
            let _ = out.flush();
        }
    });
    if let Err(e) = spawned {
        tracing::warn!("recording: its writer not started ({e})");
        return;
    }
    let (cpu, gpu) = super::specs::names();
    let mut head = String::new();
    let _ = writeln!(head, "Mudskipper x Larp: the numbers recorded, from F2 to F2 (F4: a mark)");
    let _ = writeln!(head, "started {clock} local time; {gpu}; {cpu}; frame-rate cap {}", cap_text(crate::frame::rate_cap()));
    let _ = writeln!(head, "lines: [clock +seconds] figures of the last second, once a second; f <frame> <+seconds> <ms> for each frame;");
    let _ = writeln!(head, "HITCH for a frame of {HITCH_MS} ms or more and {HITCH_TIMES} times the typical; MARK for each F4.");
    let _ = writeln!(head);
    let _ = lines.send(head);
    tracing::info!("recording: started, {}", path.display());
    *held = Some(Recording {
        started: Instant::now(),
        path,
        lines,
        times: Vec::new(),
        recent: VecDeque::with_capacity(TYPICAL_OF + 1),
        hitches: 0,
        marks: 0,
        last_line: None,
    });
    ON.store(true, Ordering::Release);
    drop(held);
    perf::want(perf::FOR_RECORDING, true);
    super::specs::sync();
}

fn stop() {
    let Some(r) = now().take() else { return };
    ON.store(false, Ordering::Release);
    perf::want(perf::FOR_RECORDING, false);
    let summary = summary(&r);
    let (_, clock) = local_time();
    let _ = r.lines.send(format!("\nended {clock} local time\n{summary}\n"));
    tracing::info!("recording: ended, {}: {summary}", r.path.display());
    *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some((r.path.clone(), summary));
    // The writer ends when the last sender goes.
    drop(r);
    super::specs::sync();
}

fn cap_text(cap: u32) -> String {
    match cap {
        0 => "not known yet".to_owned(),
        1000.. => "none".to_owned(),
        c => format!("{c} fps"),
    }
}

/// The whole recording in one line.
fn summary(r: &Recording) -> String {
    let secs = r.started.elapsed().as_secs_f64();
    let n = r.times.len();
    if n == 0 {
        return format!("{:.0} s, no frames", secs);
    }
    let total_ms: f64 = r.times.iter().map(|&t| f64::from(t)).sum();
    let mut slowest = r.times.clone();
    slowest.sort_by(|a, b| b.total_cmp(a));
    let low = |share: f64| {
        let k = ((n as f64 * share).ceil() as usize).max(1);
        slowest[..k].iter().map(|&t| f64::from(t)).sum::<f64>() / k as f64
    };
    let median = slowest[n / 2];
    format!(
        "{}, {n} frames: {:.1} fps on average (median frame {median:.1} ms), 1% low {:.1} fps ({:.1} ms), 0.1% low {:.1} fps ({:.1} ms), longest {:.0} ms; {} hitches, {} marks",
        clock_of(secs as u64),
        n as f64 * 1000.0 / total_ms.max(1.0),
        1000.0 / low(0.01),
        low(0.01),
        1000.0 / low(0.001),
        low(0.001),
        slowest[0],
        r.hitches,
        r.marks,
    )
}

/// F4: a mark in the recording running (none without one). True if marked.
pub fn mark() -> bool {
    let mut held = now();
    let Some(r) = held.as_mut() else { return false };
    r.marks += 1;
    let (_, clock) = local_time();
    let _ = r.lines.send(format!("MARK {} [{clock} +{:.2}s]\n", r.marks, r.started.elapsed().as_secs_f64()));
    true
}

/// A frame of the title reached the present, `ms` after the one before
/// (the performance sampler's, `super::perf`).
pub(crate) fn frame(ms: f32) {
    if !recording() {
        return;
    }
    let mut held = now();
    let Some(r) = held.as_mut() else { return };
    let at = r.started.elapsed().as_secs_f64();
    r.times.push(ms);
    let mut line = format!("f {} +{at:.3} {ms:.2}\n", r.times.len());
    let mut sorted: Vec<f32> = r.recent.iter().copied().collect();
    sorted.sort_by(f32::total_cmp);
    let typical = sorted.get(sorted.len() / 2).copied();
    if let Some(typical) = typical.filter(|_| sorted.len() >= 10)
        && ms >= HITCH_MS
        && ms >= HITCH_TIMES * typical
    {
        r.hitches += 1;
        let [_, _, making, waiting] = crate::pipeline::host_counts();
        let (_, clock) = local_time();
        let _ = write!(
            line,
            "HITCH {} [{clock} +{at:.2}s] {ms:.0} ms against a typical {typical:.1} ms; pipelines being made {making}, queued {}\n",
            r.hitches,
            waiting.saturating_sub(making)
        );
    }
    r.recent.push_back(ms);
    if r.recent.len() > TYPICAL_OF {
        r.recent.pop_front();
    }
    let _ = r.lines.send(line);
}

/// The numbers were counted again (four times a second): a line once a
/// second.
pub(crate) fn refreshed(n: &Numbers) {
    if !recording() {
        return;
    }
    let mut held = now();
    let Some(r) = held.as_mut() else { return };
    let at = Instant::now();
    if r.last_line.is_some_and(|l| at.duration_since(l).as_secs_f32() < 1.0) {
        return;
    }
    r.last_line = Some(at);
    let (_, clock) = local_time();
    let line = format!("[{clock} +{:.0}s] {}\n", r.started.elapsed().as_secs_f64(), line_of(n));
    let _ = r.lines.send(line);
}

/// The numbers in one line.
pub fn line_of(n: &Numbers) -> String {
    let mut s = String::new();
    let ms = |v: Option<f32>| v.map_or_else(|| "-".to_owned(), |v| format!("{v:.1} ms"));
    match (n.fps, n.frame_ms) {
        (Some(f), Some(t)) => {
            let _ = write!(s, "{f:.1} fps {t:.1} ms");
        }
        _ => s.push_str("- fps"),
    }
    if let Some(shown) = n.shown_fps {
        let _ = write!(s, " (shown {shown:.0} fps)");
    }
    let _ = write!(s, " | 1% low {} | 0.1% low {} | longest {}", ms(n.low_1_ms), ms(n.low_01_ms), ms(n.longest_ms));
    if let (Some(b), Some(c)) = (n.gpu_busy, n.copied_mb) {
        let _ = write!(s, " | GPU {b:.0}% {c:.0} MB/frame");
    }
    let _ = write!(s, " | RAM {:.1} GB", n.ram_gb);
    if let Some([u, t, b]) = n.vram_gb {
        let _ = write!(s, " | VRAM {u:.1}/{t:.1}/{b:.1} GB");
    }
    if let Some([u, b]) = n.shared_gb {
        let _ = write!(s, " | shared {u:.1}/{b:.1} GB");
    }
    let _ = write!(s, " | pipelines {}", n.pipelines);
    if n.making + n.queued > 0 {
        let _ = write!(s, " (making {}, queued {})", n.making, n.queued);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_clock_reads_minutes_and_hours() {
        assert_eq!(clock_of(0), "00:00");
        assert_eq!(clock_of(83), "01:23");
        assert_eq!(clock_of(3723), "1:02:03");
    }

    #[test]
    fn a_line_holds_every_figure_known() {
        let n = Numbers {
            fps: Some(34.2),
            frame_ms: Some(29.2),
            shown_fps: Some(68.0),
            low_1_ms: Some(41.0),
            gpu_busy: Some(92.0),
            copied_mb: Some(12.0),
            ram_gb: 9.1,
            vram_gb: Some([11.2, 14.0, 15.2]),
            pipelines: 94_723,
            ..Numbers::default()
        };
        let line = line_of(&n);
        assert!(line.starts_with("34.2 fps 29.2 ms (shown 68 fps)"), "{line}");
        assert!(line.contains("1% low 41.0 ms | 0.1% low - |"), "{line}");
        assert!(line.contains("GPU 92% 12 MB/frame"), "{line}");
        assert!(line.contains("VRAM 11.2/14.0/15.2 GB"), "{line}");
        assert!(line.ends_with("pipelines 94723"), "{line}");
    }
}
