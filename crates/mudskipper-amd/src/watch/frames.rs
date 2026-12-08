//! The frame log every run writes by itself (no F2): `frames-<stamp>.log`
//! beside the play log (`MUD_LOG_FILE`), one line per frame (its time, the
//! card's time in it, our submitting thread's) and each second a summary
//! with the fault counters. The bug report takes it with the play log.
//!
//! Cheap by design: a frame is a few numbers into a buffer under one lock;
//! the file is written once a second.

use std::fmt::Write as _;
use std::io::Write as _;
use std::sync::Mutex;

/// One frame's times, in milliseconds.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Frame {
    /// Present to present.
    pub(crate) ms: f32,
    /// The card's busy time in the frame (0 until measured).
    pub(crate) card_ms: f32,
    /// Our submitting thread's work in the frame.
    pub(crate) submit_ms: f32,
}

/// A second's (or any span's) numbers over its frames.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Summary {
    pub(crate) frames: usize,
    pub(crate) fps: f32,
    pub(crate) mean_ms: f32,
    pub(crate) longest_ms: f32,
    /// Frames per second over the slowest 1% of frames (at least one).
    pub(crate) low_1: f32,
    /// Frames slower than 45 fps (22.2 ms), and over the hitch line (33 ms).
    pub(crate) under_45: usize,
    pub(crate) hitches: usize,
    pub(crate) card_ms: f32,
    pub(crate) submit_ms: f32,
}

/// The numbers over `frames`.
pub(crate) fn summary(frames: &[Frame]) -> Summary {
    if frames.is_empty() {
        return Summary::default();
    }
    let n = frames.len();
    let total: f32 = frames.iter().map(|f| f.ms).sum();
    let mut sorted: Vec<f32> = frames.iter().map(|f| f.ms).collect();
    sorted.sort_by(f32::total_cmp);
    let slowest = n.div_ceil(100);
    let slow_mean = sorted[n - slowest..].iter().sum::<f32>() / slowest as f32;
    Summary {
        frames: n,
        fps: if total > 0.0 { 1000.0 * n as f32 / total } else { 0.0 },
        mean_ms: total / n as f32,
        longest_ms: sorted[n - 1],
        low_1: if slow_mean > 0.0 { 1000.0 / slow_mean } else { 0.0 },
        under_45: frames.iter().filter(|f| f.ms > 1000.0 / 45.0).count(),
        hitches: frames.iter().filter(|f| f.ms > 33.0).count(),
        card_ms: frames.iter().map(|f| f.card_ms).sum::<f32>() / n as f32,
        submit_ms: frames.iter().map(|f| f.submit_ms).sum::<f32>() / n as f32,
    }
}

/// What the engine holds and moved, since the start: one line a second.
#[cfg(windows)]
fn engine_line() -> String {
    let [taken, back, unreadable] = crate::copies::counts();
    let [buffers, windows] = crate::copies::made();
    let [textures, uploads, uploaded, not_detiled] = crate::resource::host::counts();
    let (cached, translated) = crate::shader_cache::counts();
    let [containers, _] = crate::pipeline::kept();
    let [buffer_bytes, window_bytes] = crate::copies::bytes();
    let [card_held, card_up, card_down, kept_title] = crate::copies::card_counts();
    let (block_count, block_bytes) = crate::descriptor::blocks::counts();
    let (texture_blocks, texture_block_bytes, texture_pieces) = crate::resource::blocks::counts();
    let (twin_copies, twin_missed) = crate::draw::twin_counts();
    let (placed_replaced, placed_held) = crate::resource::host::placed_counts();
    let (aliased, not_aliased) = crate::descriptor::host::alias_counts();
    let (staged, own_staging, staging_buffers) = crate::resource::staging::counts();
    let [would_keep, would_keep_bytes] = crate::resource::host::would_keep_counts();
    let memory = crate::host::host().and_then(|h| h.video_memory()).map_or_else(String::new, |[budget, used, shared_budget, shared]| {
        format!(" | card memory {} of {} MiB ({:.0}%), PC memory {} of {} MiB", used >> 20, budget >> 20, 100.0 * used as f64 / budget.max(1) as f64, shared >> 20, shared_budget >> 20)
    });
    format!(
        "ENGINE texture checks put off {} (while memory settled {}) | copies {buffers} buffers ({} MiB) + {windows} windows ({} MiB), card sides {} MiB (up {} MiB, read back {} MiB, {} KiB kept for the title's own writes), {} MiB taken, {} MiB back, {} KiB unreadable, {} KiB unwatched, {} forgotten ranges | textures {textures} (placed {placed_held}, {placed_replaced} replaced, {} slots let go of them), uploads {uploads} ({} MiB; {} put off to a later frame, {} shown as zeros meanwhile), not detiled {not_detiled}, put off mid-stream {}, views held on fewer levels {}, blocks {} ({} MiB in {} pieces), let go for room {}, staging rooms {staged} (own buffers {own_staging}, {staging_buffers} staging buffers), a kept cache would have saved {} uploads ({} MiB) | targets: depth twin copies {} ({} not made off the direct queue), views over targets {} ({} not matched), target copies into views {} | pipelines {}, shaders {containers} ({cached} cached, {translated} translated), {} views kept, {} slots made again, buffer views past their copy {} (windows made longer {}), {} constant blocks ({} MiB) | {}{memory}",
        crate::resource::host::rechecks_put_off(),
        crate::resource::host::settled_put_off(),
        buffer_bytes >> 20,
        window_bytes >> 20,
        card_held >> 20,
        card_up >> 20,
        card_down >> 20,
        kept_title >> 10,
        taken >> 20,
        back >> 20,
        unreadable >> 10,
        super::pages::unwatched_bytes() >> 10,
        super::pages::forgotten_ranges(),
        crate::descriptor::host::released_slots(),
        uploaded >> 20,
        crate::resource::host::upload_counts().0,
        crate::resource::host::upload_counts().1,
        crate::resource::host::partial_reads(),
        crate::descriptor::host::held_views(),
        texture_blocks,
        texture_block_bytes >> 20,
        texture_pieces,
        crate::resource::host::let_go(),
        would_keep,
        would_keep_bytes >> 20,
        twin_copies,
        twin_missed,
        aliased,
        not_aliased,
        crate::draw::alias_copies(),
        crate::pipeline::made(),
        crate::descriptor::views_kept(),
        crate::descriptor::host::remade(),
        crate::descriptor::host::outside_views(),
        crate::copies::longer_windows(),
        block_count,
        block_bytes >> 20,
        crate::pipeline::book::line(),
    )
}

/// The PARTS line (after a line break), over the second's frames.
#[cfg(windows)]
fn parts_line(frames: usize) -> String {
    format!("\n{}", super::parts::second_line(frames))
}

#[cfg(not(windows))]
fn parts_line(_: usize) -> String {
    String::new()
}

#[cfg(not(windows))]
fn engine_line() -> String {
    String::new()
}

/// The summary's line.
pub(crate) fn summary_line(s: &Summary, low_10s: f32) -> String {
    format!(
        "SECOND {:.1} fps | mean {:.1} ms, longest {:.1}, 1% low {:.1} fps (10 s: {:.1}) | under 45 fps {} of {}, over 33 ms {} | card {:.1} ms | submit {:.1} ms",
        s.fps, s.mean_ms, s.longest_ms, s.low_1, low_10s, s.under_45, s.frames, s.hitches, s.card_ms, s.submit_ms
    )
}

struct Log {
    file: Option<std::io::BufWriter<std::fs::File>>,
    /// Lines not yet written.
    text: String,
    /// This second's frames, and the last ten seconds'.
    second: Vec<Frame>,
    ten: std::collections::VecDeque<Vec<Frame>>,
    count: u64,
    second_began: Option<std::time::Instant>,
}

static LOG: Mutex<Option<Log>> = Mutex::new(None);

/// The frame log's path for the play log `play`: `frames-` in place of `play-`.
pub(crate) fn path_beside(play: &std::path::Path) -> std::path::PathBuf {
    let name = play.file_name().and_then(|n| n.to_str()).unwrap_or("play.log");
    let name = name.strip_prefix("play-").map_or_else(|| format!("frames-{name}"), |rest| format!("frames-{rest}"));
    play.with_file_name(name)
}

/// Opens the log beside `MUD_LOG_FILE` (or nowhere: then frames are summed
/// into the play log's lines only).
pub(crate) fn start() {
    let file = std::env::var_os("MUD_LOG_FILE").and_then(|play| {
        let path = path_beside(std::path::Path::new(&play));
        match std::fs::File::create(&path) {
            Ok(f) => {
                tracing::info!(path = %path.display(), "frame log (the new AMD engine)");
                Some(std::io::BufWriter::new(f))
            }
            Err(e) => {
                tracing::warn!(error = %e, path = %path.display(), "no frame log");
                None
            }
        }
    });
    let mut log = LOG.lock().unwrap_or_else(|e| e.into_inner());
    if log.is_none() {
        *log = Some(Log { file, text: String::new(), second: Vec::new(), ten: Default::default(), count: 0, second_began: None });
    }
}

static PRESENTS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Milliseconds since the engine first asked (idle times, settling).
pub(crate) fn millis() -> u64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64
}

/// Presents shown since the start.
pub(crate) fn presents() -> u64 {
    PRESENTS.load(std::sync::atomic::Ordering::Relaxed)
}

/// A present was shown: the frame's time is since the last one, with the
/// card's and our submitting's time in it (`parts`).
#[cfg(windows)]
pub(crate) fn presented() {
    PRESENTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    static LAST: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    let now = std::time::Instant::now();
    let last = LAST.lock().unwrap_or_else(|e| e.into_inner()).replace(now);
    if let Some(last) = last {
        let (card_ms, submit_ms) = super::parts::take_frame();
        frame(Frame { ms: now.duration_since(last).as_secs_f32() * 1000.0, card_ms, submit_ms });
    }
}

/// One frame shown. Once a second the summary and the fault line are added
/// and the buffer is written.
pub(crate) fn frame(f: Frame) {
    let mut guard = LOG.lock().unwrap_or_else(|e| e.into_inner());
    let Some(log) = guard.as_mut() else {
        return;
    };
    log.count += 1;
    let _ = writeln!(log.text, "frame {} {:.2} ms | card {:.2} ms | submit {:.2} ms", log.count, f.ms, f.card_ms, f.submit_ms);
    log.second.push(f);
    if let Some(half) = super::ab::frame(f.ms, f.card_ms) {
        tracing::info!("{half}");
        let _ = writeln!(log.text, "{half}");
    }
    let now = std::time::Instant::now();
    let began = *log.second_began.get_or_insert(now);
    if now.duration_since(began).as_secs_f32() < 1.0 {
        return;
    }
    let s = summary(&log.second);
    log.ten.push_back(std::mem::take(&mut log.second));
    while log.ten.len() > 10 {
        log.ten.pop_front();
    }
    let all: Vec<Frame> = log.ten.iter().flatten().copied().collect();
    let line = summary_line(&s, summary(&all).low_1);
    let faults = super::faults::line();
    let engine = engine_line();
    let _ = writeln!(log.text, "{line}\n{faults}\n{engine}{}", parts_line(s.frames));
    tracing::info!("{line}; {faults}");
    log.second_began = Some(now);
    if let Some(file) = log.file.as_mut() {
        let _ = file.write_all(log.text.as_bytes());
        let _ = file.flush();
    }
    log.text.clear();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(ms: f32) -> Frame {
        Frame { ms, card_ms: ms * 0.9, submit_ms: 5.0 }
    }

    #[test]
    fn the_numbers_of_a_span() {
        // 99 frames of 20 ms and one of 50: 1% low is that one.
        let mut frames: Vec<Frame> = (0..99).map(|_| f(20.0)).collect();
        frames.push(f(50.0));
        let s = summary(&frames);
        assert_eq!(s.frames, 100);
        assert!((s.mean_ms - 20.3).abs() < 1e-3);
        assert_eq!(s.longest_ms, 50.0);
        assert!((s.low_1 - 20.0).abs() < 1e-3);
        assert_eq!(s.under_45, 1);
        assert_eq!(s.hitches, 1);
        assert!((s.fps - 1000.0 * 100.0 / 2030.0).abs() < 1e-3);
        assert_eq!(summary(&[]), Summary::default());
    }

    #[test]
    fn the_log_sits_beside_the_play_log() {
        let p = std::path::Path::new(r"C:\x\logs\play-1796717658.log");
        assert_eq!(path_beside(p), std::path::Path::new(r"C:\x\logs\frames-1796717658.log"));
        assert_eq!(path_beside(std::path::Path::new("other.log")), std::path::Path::new("frames-other.log"));
    }

    #[test]
    fn a_summary_line_reads() {
        let line = summary_line(&summary(&[f(20.0), f(40.0)]), 25.0);
        assert!(line.starts_with("SECOND 33.3 fps"), "{line}");
        assert!(line.contains("over 33 ms 1"), "{line}");
    }
}
