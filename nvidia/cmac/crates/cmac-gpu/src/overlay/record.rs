//! The recording, F2 to F2: a line for every frame, a line a second, a line
//! for each hitch and each mark (F4), in a text file of its own in
//! `%LOCALAPPDATA%\mudskipper\recordings`, with a summary at the end. From
//! Mudskipper's recorder (`mudskipper-gpu` `overlay/record.rs`,
//! GPL-3.0-or-later): the same file names, stamps and line formats, so one
//! reading serves both engines; the head says "engine: NVIDIA (CMAC)" (the CMAC Engine, 2026-12-12). What
//! this engine does not measure (Mudskipper's per-frame waits, the
//! card's costs by program) is left out. With `CMAC_REC_PICTURES=1` the
//! upscaler's pictures are taken while it records (`super::pictures`); the
//! timed test (`]`, `super::script`) marks it step by step and names the
//! summary's parts after its steps.
//!
//! Not recording, a frame reads a few atomics here; F5's specs and the
//! recording's mark share the top right corner (`super::specs`).

use std::collections::VecDeque;
use std::io::Write as _;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};

/// A hitch: a frame at least this long (ms) ...
const HITCH_MS: f32 = 50.0;
/// ... and this many times the typical frame.
const HITCH_TIMES: f32 = 1.6;
/// The 1% low of the second lines is over this many seconds of frames.
const LOW_OVER_MS: f32 = 10_000.0;
/// How often the lines go to disk and the corner's mark is made anew.
const FLUSH: Duration = Duration::from_millis(250);

static ON: AtomicBool = AtomicBool::new(false);
static NOW: Mutex<Option<Recording>> = Mutex::new(None);

/// What the second's line is made from.
#[derive(Default)]
struct Second {
    frames: u32,
    ms: f32,
    worst: f32,
    card_ms: f32,
    submit_ms: f32,
    draws: u64,
}

/// The plan's reading of a second's card and submit times (master plan,
/// section III-8; 2026-12-07, for R2-B1): the card busy for 95% of the frame
/// or more is a GPU-bound second (0); the submit thread busy for 90% of the
/// frame or more while the card is busy under 85%, CPU-bound on our side (1);
/// anything else, neither alone (2: the title's own threads, or both near
/// their limit). So a run's summary says which side to work on. Mudskipper's
/// recording has the same.
fn bound(card_busy: f64, submit_ms: f64, frame_ms: f64) -> usize {
    if card_busy >= 95.0 {
        0
    } else if card_busy < 85.0 && frame_ms > 0.0 && submit_ms >= 0.9 * frame_ms {
        1
    } else {
        2
    }
}

/// The summary's line of [`bound`]'s seconds; none without a second line.
fn bound_line(seconds: [u64; 3]) -> Option<String> {
    let all: u64 = seconds.iter().sum();
    (all > 0).then(|| {
        let share = |i: usize| 100.0 * seconds[i] as f64 / all as f64;
        format!(
            "Bound (the plan's III-8 reading of each second): card {:.0}% · our submit thread {:.0}% · neither alone {:.0}%",
            share(0),
            share(1),
            share(2)
        )
    })
}

/// The second lines' means, for the summary.
#[derive(Default)]
struct Sums {
    lines: u64,
    card_busy: f64,
    card_ms: f64,
    submit_ms: f64,
    /// The seconds by [`bound`]'s reading (2026-12-07).
    bound: [u64; 3],
}

struct Recording {
    out: std::io::BufWriter<std::fs::File>,
    path: std::path::PathBuf,
    began: Instant,
    /// The frame before's moment, and the counters then.
    last: Option<Instant>,
    clocks: [u64; 3],
    drawn: u64,
    next_line: f64,
    flushed: Instant,
    marks: u64,
    hitches: u64,
    frames: Vec<f32>,
    draws: Vec<u32>,
    marks_at: Vec<usize>,
    /// Each part's name (the timed test's steps; empty for none): the
    /// part before the first mark, then the part after each mark.
    part_names: Vec<String>,
    typical: f32,
    second: Second,
    /// The last [`LOW_OVER_MS`] of frames, and their sum.
    recent: VecDeque<f32>,
    recent_ms: f32,
    presents: (Instant, u64),
    /// Draws left out so far (no pipeline, no run of view slots) at the last second's line.
    skipped: u64,
    cpu: Option<[u64; 3]>,
    size: Option<[u32; 2]>,
    upscaler: String,
    sums: Sums,
}

impl Recording {
    fn write(&mut self, text: &str) {
        let at = self.began.elapsed().as_secs_f64();
        let _ = writeln!(self.out, "{} {}  {text}", clock_text(clock()), since_text(at));
    }
}

fn lock() -> std::sync::MutexGuard<'static, Option<Recording>> {
    NOW.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether a recording runs.
pub fn recording() -> bool {
    ON.load(Relaxed)
}

/// How long the recording running has run (s), if one does.
pub(crate) fn seconds() -> Option<u64> {
    if !recording() {
        return None;
    }
    lock().as_ref().map(|r| r.began.elapsed().as_secs())
}

/// F2: starts a recording, or stops the one running.
pub fn toggle() {
    if recording() { stop() } else { start() }
}

fn folder() -> Option<std::path::PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")?;
    Some(std::path::PathBuf::from(base).join("mudskipper").join("recordings"))
}

/// Starts a recording, if none runs.
pub fn start() {
    let mut now = lock();
    if now.is_some() {
        return;
    }
    let c = clock();
    let made = (|| -> std::io::Result<(std::fs::File, std::path::PathBuf)> {
        let folder = folder().ok_or_else(|| std::io::Error::other("LOCALAPPDATA is not set"))?;
        std::fs::create_dir_all(&folder)?;
        let path = folder.join(format!(
            "recording-{:04}-{:02}-{:02}-{:02}{:02}{:02}.txt",
            c[0], c[1], c[2], c[3], c[4], c[5]
        ));
        Ok((std::fs::File::create(&path)?, path))
    })();
    let (file, path) = match made {
        Ok(made) => made,
        Err(e) => {
            tracing::warn!(error = %e, "recording: could not start");
            return;
        }
    };
    let began = Instant::now();
    let mut r = Recording {
        out: std::io::BufWriter::new(file),
        path,
        began,
        last: None,
        clocks: crate::host::frame_clocks(),
        drawn: crate::draw::drawn(),
        next_line: 1.0,
        flushed: began,
        marks: 0,
        hitches: 0,
        frames: Vec::new(),
        draws: Vec::new(),
        marks_at: Vec::new(),
        part_names: vec![String::new()],
        typical: 0.0,
        second: Second::default(),
        recent: VecDeque::new(),
        recent_ms: 0.0,
        presents: (began, super::perf::presents()),
        skipped: skipped_so_far(),
        cpu: cpu_times(),
        size: None,
        upscaler: String::new(),
        sums: Sums::default(),
    };
    for line in head(c) {
        let _ = writeln!(r.out, "{line}");
    }
    if let Some(line) = super::pictures::begin(&r.path, began) {
        let _ = writeln!(r.out, "{line}");
    }
    let _ = crate::gdfg::mudvision::slidecap::begin(&r.path, began).map(|line| writeln!(r.out, "{line}"));
    let _ = writeln!(r.out);
    let _ = r.out.flush();
    tracing::info!(path = %r.path.display(), "recording: started (F2)");
    *now = Some(r);
    ON.store(true, Relaxed);
    drop(now);
    super::specs::refresh();
}

/// The recording's head: when, the engine, this PC, the run and every
/// `CMAC_*` variable given.
fn head(c: [u16; 7]) -> Vec<String> {
    let mut lines = vec![
        format!(
            // (The one that plays, by its own name, since 2026-12-28; "NVIDIA (CMAC)" before.)
            "Mudskipper recording · started {:04}-{:02}-{:02} {} · engine: {}",
            c[0],
            c[1],
            c[2],
            clock_text(c),
            crate::engine_name()
        ),
        LEGEND.to_owned(),
    ];
    let (total, _) = super::specs::ram_now();
    lines.push(match super::specs::info() {
        Some(i) => format!(
            "System: GPU {} ({:.1} GB, driver {}) · CPU {} · RAM {} · {}",
            i.gpu,
            i.vram as f64 / f64::from(1u32 << 30),
            i.driver,
            i.cpu,
            super::specs::ram_line(&i.ram, total),
            i.os
        ),
        None => "System: not known yet (no device)".to_owned(),
    });
    lines.push(format!(
        "Run: frame cap {} · upscaler {} · frame generation {} · measuring the card off",
        crate::frame::cap_text(),
        super::specs::upscaler_text(),
        super::specs::generation_text()
    ));
    let mut given: Vec<(String, String)> =
        std::env::vars().filter(|(name, _)| name.starts_with("CMAC_")).map(|(n, v)| (n, v.trim().to_owned())).collect();
    given.sort();
    let given: Vec<String> = given.into_iter().map(|(n, v)| format!("{n}={v}")).collect();
    lines.push(format!("Switches given at launch: {}", if given.is_empty() { "none".to_owned() } else { given.join(" · ") }));
    lines
}

/// Stops the recording running, if one does.
pub fn stop() {
    ON.store(false, Relaxed);
    let Some(mut r) = lock().take() else { return };
    let seconds = r.began.elapsed().as_secs_f64();
    if let Some(line) = super::pictures::end() {
        r.write(&line);
    }
    crate::gdfg::mudvision::slidecap::end().inspect(|line| r.write(line));
    let _ = writeln!(r.out);
    for line in summary(&r.frames, &r.draws, &r.marks_at, &r.part_names, seconds, r.hitches, r.marks, &r.sums) {
        let _ = writeln!(r.out, "{line}");
    }
    let _ = r.out.flush();
    // (Its lines on disk: the flipbook takes those of the pictures' frames.)
    super::pictures::save();
    crate::gdfg::mudvision::slidecap::save();
    tracing::info!(path = %r.path.display(), seconds, hitches = r.hitches, "recording: stopped (F2)");
    super::specs::refresh();
}

/// F4: a mark at this moment ("something happened here").
pub fn mark() {
    // 2026-12-22. The log has the moment whether a recording runs or not (without one the key
    // did nothing), with what the promoted bindings read so far.
    static MARKS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let number = MARKS.fetch_add(1, Relaxed) + 1;
    tracing::info!(number, recording = recording(), "MARK (F4): the player marked this moment");
    crate::draw::promoted::say_raws();
    // (The black box marks every F4, recording or not, 2026-12-22.)
    crate::blackbox::mark_f4();
    if !recording() {
        return;
    }
    let mut now = lock();
    let Some(r) = now.as_mut() else { return };
    r.marks += 1;
    let n = r.marks;
    r.marks_at.push(r.frames.len());
    r.part_names.push(String::new());
    r.write(&format!("MARK {n} ---------------------------------------- (F4)"));
    let _ = r.out.flush();
}

/// A step of the timed test (`super::script`): a mark saying `said`, its
/// part named `name`. With no frame since the start or the mark before, the
/// part there is named instead, and the line says AUTO.
pub(crate) fn mark_as(name: &str, said: &str) {
    let mut now = lock();
    let Some(r) = now.as_mut() else { return };
    let at = r.frames.len();
    if r.marks_at.last().copied().unwrap_or(0) == at {
        if let Some(last) = r.part_names.last_mut() {
            *last = name.to_owned();
        }
        r.write(&format!("AUTO {said}"));
    } else {
        r.marks += 1;
        let n = r.marks;
        r.marks_at.push(at);
        r.part_names.push(name.to_owned());
        r.write(&format!("MARK {n} ---------------------------------------- {said}"));
    }
    let _ = r.out.flush();
}

/// A report line of the card's costs or the title's waits
/// (`CMAC_CARD_TIMES`, every five seconds): to the log as before, and while
/// recording into the recording too, as `TAG: line` (engine exchange
/// §4.13: the NVIDIA runs read from their recording, as Mudskipper's).
pub(crate) fn logged(tag: &str, line: String) {
    tracing::info!("{line}");
    if recording() {
        note(&format!("{tag}: {line}"));
    }
}

/// A line of the timed test's (`super::script`), while recording.
pub(crate) fn note(text: &str) {
    let mut now = lock();
    let Some(r) = now.as_mut() else { return };
    r.write(text);
    let _ = r.out.flush();
}

/// For the top right corner: how long the recording runs so far, the
/// pictures (`super::pictures`) and the timed test (`super::script`), a
/// line each; none for nothing.
pub(crate) fn corner() -> Vec<String> {
    let mut lines = Vec::new();
    if recording()
        && let Some(seconds) = lock().as_ref().map(|r| r.began.elapsed().as_secs())
    {
        lines.push(format!("REC {:02}:{:02}  F4 mark  F2 stop", seconds / 60, seconds % 60));
    }
    lines.extend(super::pictures::corner());
    lines.extend(super::script::corner());
    lines
}

/// One of the title's frames reached the host's present.
pub(crate) fn frame() {
    super::bench::frame();
    // (The test scripts' automatic recording and view line, 2026-12-22.)
    crate::testtools::frame();
    if super::script::active() {
        super::script::tick();
    }
    if !recording() {
        if super::specs::shown() || super::script::active() || super::bench::on() || super::pictures::corner_busy() {
            specs_tick();
        }
        return;
    }
    let now = Instant::now();
    let clocks = crate::host::frame_clocks();
    let drawn = crate::draw::drawn();
    let refresh = {
        let mut held = lock();
        let Some(r) = held.as_mut() else { return };
        r.frame(now, clocks, drawn)
    };
    if refresh {
        super::specs::refresh();
    }
}

/// The specs alone: made anew once a second.
fn specs_tick() {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if last.is_some_and(|t| t.elapsed() < Duration::from_secs(1)) {
        return;
    }
    *last = Some(Instant::now());
    drop(last);
    super::specs::refresh();
}

/// The change of a counter that starts again from 0 at the frame line.
fn since(now: u64, before: u64) -> u64 {
    if now >= before { now - before } else { now }
}

impl Recording {
    /// Counts a frame; whether the corner is to be made anew.
    fn frame(&mut self, now: Instant, clocks: [u64; 3], drawn: u64) -> bool {
        let Some(last) = self.last.replace(now) else {
            (self.clocks, self.drawn) = (clocks, drawn);
            return false;
        };
        let ms = now.duration_since(last).as_secs_f32() * 1000.0;
        let [prepared, waited, idle] = [0, 1, 2].map(|i| since(clocks[i], self.clocks[i]) as f32 / 1000.0);
        let draws = drawn.saturating_sub(self.drawn);
        (self.clocks, self.drawn) = (clocks, drawn);
        let submit_ms = prepared + waited;
        let card_ms = (ms - idle).clamp(0.0, ms);
        self.frames.push(ms);
        self.draws.push(u32::try_from(draws).unwrap_or(u32::MAX));
        let n = self.frames.len() as u64;
        super::pictures::shown(n);
        let typical = self.typical;
        let hitch = typical > 0.0 && ms >= HITCH_MS && ms >= HITCH_TIMES * typical;
        if !hitch {
            self.typical = if typical > 0.0 { typical + (ms - typical) * 0.05 } else { ms };
        }
        let mut text = format!("frame {n} {ms:.1} ms | card {card_ms:.1} ms · submit {submit_ms:.1} ms · draws {draws}");
        if hitch {
            text.push_str(" | HITCH");
        }
        self.write(&text);
        if hitch {
            self.hitches += 1;
            let [_, _, making, waiting] = crate::pipeline::host_counts();
            let mut around = Vec::new();
            if waiting > 0 {
                around.push(format!("{making} shaders being made, {} queued", waiting.saturating_sub(making)));
            }
            around.push(format!("card {card_ms:.1} ms, submit {submit_ms:.1} ms (waiting for the card {waited:.1})"));
            around.push(format!("draws {draws}"));
            self.write(&format!("HITCH frame {n} {ms:.1} ms (typical {typical:.1}) | around it: {}", around.join(" · ")));
        }
        let s = &mut self.second;
        s.frames += 1;
        s.ms += ms;
        s.worst = s.worst.max(ms);
        s.card_ms += card_ms;
        s.submit_ms += submit_ms;
        s.draws += draws;
        self.recent.push_back(ms);
        self.recent_ms += ms;
        while self.recent.len() > 1 && self.recent_ms - self.recent[0] >= LOW_OVER_MS {
            self.recent_ms -= self.recent.pop_front().unwrap_or(0.0);
        }
        let at = self.began.elapsed().as_secs_f64();
        if at >= self.next_line {
            self.next_line = (self.next_line + 1.0).max(at.floor());
            self.second_line(now);
        }
        if now.duration_since(self.flushed) >= FLUSH {
            self.flushed = now;
            let _ = self.out.flush();
            return true;
        }
        false
    }

    /// The second's line, in Mudskipper's form.
    fn second_line(&mut self, now: Instant) {
        // The output's size and the upscaler, when they change.
        let size = super::specs::output_size();
        let upscaler = super::specs::upscaler_text().to_owned();
        if size != self.size || upscaler != self.upscaler {
            (self.size, self.upscaler) = (size, upscaler.clone());
            if let Some([w, h]) = size {
                self.write(&format!("PICTURE {w}x{h} · upscaler {upscaler} · frame generation {}", super::specs::generation_text()));
            }
        }
        let s = std::mem::take(&mut self.second);
        if s.frames == 0 || s.ms <= 0.0 {
            return;
        }
        let n = s.frames as f32;
        let fps = n * 1000.0 / s.ms;
        let presents = super::perf::presents();
        let (t0, p0) = std::mem::replace(&mut self.presents, (now, presents));
        let shown = presents.saturating_sub(p0) as f64 / now.duration_since(t0).as_secs_f64().max(1e-3);
        let mut parts = Vec::new();
        // The rate shown with any frame generation, Streamline's DLSS-G and XeSS's among it.
        let (each, _, _, streamline) = super::perf::generation();
        parts.push(match super::perf::shown_fg_fps(f64::from(fps), Some(shown), each, streamline) {
            Some(shown) => format!("{shown:.1} fps ({fps:.1} real)"),
            None => format!("{fps:.1} fps"),
        });
        // (2026-12-22: the mean of the slowest hundredth, as F3's panels and the summary have
        // it, `super::perf::slowest`. It was the frame at the 99th percentile.)
        let low = super::perf::slowest(self.recent.iter().copied()).map_or(0.0, |lows| lows[0]);
        parts.push(format!(
            "{:.1} ms, longest {:.0}, 1% low {:.0} fps over 10 s",
            s.ms / n,
            s.worst,
            1000.0 / low.max(1e-3)
        ));
        let busy = (100.0 * s.card_ms / s.ms).clamp(0.0, 100.0);
        parts.push(format!("card {busy:.0}% {:.1} ms", s.card_ms / n));
        parts.push(format!("submit {:.1} ms", s.submit_ms / n));
        // Skipped: draws left out this second, a real count since 2026-12-21 (a 0 before).
        let skipped = skipped_so_far();
        let left_out = skipped.saturating_sub(std::mem::replace(&mut self.skipped, skipped));
        parts.push(format!("draws {}, skipped {left_out}", s.draws / u64::from(s.frames)));
        let [_, _, making, waiting] = crate::pipeline::host_counts();
        if waiting > 0 {
            parts.push(format!("shaders making {making}"));
        }
        if let Some(g) = crate::host::host().and_then(|h| h.video_memory_groups()) {
            parts.push(format!("VRAM {:.1}/{:.1} GiB", gib(g[0][1]), gib(g[0][0])));
        }
        let (total, used) = super::specs::ram_now();
        parts.push(format!("RAM {:.1}/{:.0} GiB", gib(used), gib(total)));
        let cpu = cpu_times();
        if let (Some(before), Some(after)) = (self.cpu, cpu) {
            let [idle, kernel, user] = [0, 1, 2].map(|i| after[i].saturating_sub(before[i]));
            let all = kernel + user;
            if all > 0 {
                parts.push(format!("CPU {:.0}%", 100.0 * all.saturating_sub(idle) as f64 / all as f64));
            }
        }
        self.cpu = cpu;
        self.write(&parts.join(" | "));
        self.sums.lines += 1;
        self.sums.card_busy += f64::from(busy);
        self.sums.card_ms += f64::from(s.card_ms / n);
        self.sums.submit_ms += f64::from(s.submit_ms / n);
        // Which side held the second, by the plan's III-8 rule (2026-12-07).
        self.sums.bound[bound(f64::from(busy), f64::from(s.submit_ms / n), f64::from(s.ms / n))] += 1;
    }
}

fn gib(bytes: u64) -> f64 {
    bytes as f64 / f64::from(1u32 << 30)
}

/// The system's idle, kernel (with idle) and user times, 100 ns.
pub(super) fn cpu_times() -> Option<[u64; 3]> {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::GetSystemTimes;
    let mut t = [FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 }; 3];
    // SAFETY: three times for the call to fill.
    let [idle, kernel, user] = &mut t;
    (unsafe { GetSystemTimes(idle, kernel, user) } != 0)
        .then(|| t.map(|f| (u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime)))
}

// (The legend names the CMAC Engine and its CMAC_ switch name since 2026-12-12.)
const LEGEND: &str = "frame N: every frame shown, its time | the graphics card's time in it (the frame less the card's idle with nothing of ours queued), our submitting thread's (preparing and waiting for the card), the draws run; HITCH if it was one (at least 50 ms and 1.6 times the typical frame), with a line of what was around it.\nEach second: frame rate over the whole second (with frame generation, the game's own in brackets) · its mean frame time and longest frame · 1% low over the last 10 s · graphics card busy and its time a frame · our submitting thread · draws a frame · shaders being made · video memory · system memory · CPU. MARK: F4. PICTURE: the output's size, the upscaler and frame generation, when they change. With CMAC_CARD_TIMES=1, every five seconds: COSTS: the card's time per frame by what ran (by pipeline's programs, the layer's own work, the time between lists), the heaviest forty, and the draws by their last stage's program, the heaviest thirty; WAITS: the title's calls into the layer (ms inside, calls a frame, the longest), its waits for a frame event, and from its signal of a fence to the fence's value; TIMELINE: draws and submissions by the millisecond after its present; SLEEPS: the title's own Sleep calls by the place that made them; STOOD: the time submissions stood sent and not begun, by the waits ahead of them; PHASE: each render phase of 1 ms a frame or more (and lighting) by program, with draws and dispatches a frame and the first dispatch's thread groups. The NVIDIA engine (CMAC) does not measure what Mudskipper's lines hold beyond these. The 1% low and the 0.1% low are the rate at the mean frame time of the slowest 1% and 0.1% of the frames (at least one frame), as the F3 panel shows them. Recordings made before 2026-12-22 gave the frame at the 99th and the 99.9th percentile instead, which reads higher: their lows are not comparable with these.";

const TARGET_35: f32 = 1e3 / 35.0;
const TARGET_40: f32 = 25.0;

/// The share of `frames` (%) slower than `ms`.
fn share_over(frames: &[f32], ms: f32) -> f64 {
    if frames.is_empty() {
        return 0.0;
    }
    frames.iter().filter(|&&f| f > ms).count() as f64 * 100.0 / frames.len() as f64
}

/// The rate (fps) the slowest hundredth of `frames` is at: the mean time of the slowest 1% of
/// them (at least one frame), as F3's panels have it (`super::perf::slowest`). 2026-12-22: it
/// was the frame at the 99th percentile, the fastest of that hundredth, so the same frames read
/// higher in the file than on F3; the legend says so, since older files are not comparable.
fn low1(frames: &[f32]) -> f64 {
    super::perf::slowest(frames.iter().copied()).map_or(0.0, |[ms, _, _]| 1e3 / f64::from(ms).max(1e-3))
}

/// The frames that carried the work of two (a present late, the next one
/// right behind it): draws at least 1.6 times the median of the ten
/// before, and the next frame's under 0.6 times it.
fn doubled(draws: &[u32]) -> usize {
    (10..draws.len().saturating_sub(1))
        .filter(|&i| {
            let mut before = draws[i - 10..i].to_vec();
            before.sort_unstable();
            let base = f64::from(before[5]);
            base > 1000.0 && f64::from(draws[i]) >= 1.6 * base && f64::from(draws[i + 1]) < 0.6 * base
        })
        .count()
}

/// The summary at the end, in Mudskipper's form: each part between marks
/// named by `names` (the part before the first mark first; empty: none).
#[allow(clippy::too_many_arguments)]
fn summary(
    frames: &[f32],
    draws: &[u32],
    marks_at: &[usize],
    names: &[String],
    seconds: f64,
    hitches: u64,
    marks: u64,
    sums: &Sums,
) -> Vec<String> {
    let minutes = seconds / 60.0;
    let mut lines = vec![format!(
        "== Summary: {:02}:{:02} recorded · {} frames shown",
        (seconds as u64) / 60,
        (seconds as u64) % 60,
        frames.len()
    )];
    if !frames.is_empty() {
        let mut sorted = frames.to_vec();
        sorted.sort_by(f32::total_cmp);
        let at = |q: f64| sorted[((sorted.len() as f64 * q) as usize).min(sorted.len() - 1)];
        // (2026-12-22: the lows as F3's panels have them; they were `at(0.99)` and `at(0.999)`.)
        let lows = super::perf::slowest(frames.iter().copied()).unwrap_or([0.0; 3]);
        let mean = frames.iter().map(|&f| f64::from(f)).sum::<f64>() / frames.len() as f64;
        lines.push(format!(
            "Frames: mean {:.1} ms ({:.1} fps) · median {:.1} ms · 1% low {:.1} fps · 0.1% low {:.1} fps · longest {:.1} ms",
            mean,
            1e3 / mean.max(1e-3),
            at(0.5),
            1e3 / f64::from(lows[0]).max(1e-3),
            1e3 / f64::from(lows[1]).max(1e-3),
            sorted[sorted.len() - 1]
        ));
        lines.push(format!(
            "Shown slower than 30 fps (33.3 ms): {:.1}% of frames · slower than 20 fps (50 ms): {:.1}%",
            share_over(frames, 33.34),
            share_over(frames, 50.0)
        ));
        lines.push(format!(
            "Against the targets: slower than 35 fps (28.6 ms) {:.1}% of frames · slower than 40 fps (25.0 ms) {:.1}%",
            share_over(frames, TARGET_35),
            share_over(frames, TARGET_40)
        ));
    }
    let every = if hitches > 0 { format!(" (one every {:.1} s)", seconds / hitches as f64) } else { String::new() };
    lines.push(format!("Hitches: {hitches}{every} · marks: {marks} · {minutes:.1} minutes"));
    let twice = doubled(draws);
    let every = if twice > 0 { format!(" (one every {:.1} s)", seconds / twice as f64) } else { String::new() };
    lines.push(format!("Doubled frames (a present late, two frames' work in one): {twice}{every}"));
    if sums.lines > 0 {
        let n = sums.lines as f64;
        lines.push(format!(
            "Means of the second lines: card busy {:.0}% ({:.1} ms a frame) · submit {:.1} ms",
            sums.card_busy / n,
            sums.card_ms / n,
            sums.submit_ms / n
        ));
    }
    lines.extend(bound_line(sums.bound));
    if !marks_at.is_empty() && !frames.is_empty() {
        let mut bounds = vec![0];
        bounds.extend(marks_at.iter().map(|&at| at.min(frames.len())));
        bounds.push(frames.len());
        for (k, pair) in bounds.windows(2).enumerate() {
            let part = &frames[pair[0]..pair[1]];
            if part.is_empty() {
                continue;
            }
            let mean = part.iter().map(|&f| f64::from(f)).sum::<f64>() / part.len() as f64;
            let name = names.get(k).filter(|n| !n.is_empty()).map_or_else(String::new, |n| format!(" · {n}"));
            lines.push(format!(
                "Part {}{name} (frames {}-{}): mean {mean:.1} ms ({:.1} fps) · 1% low {:.1} fps · slower than 35 fps {:.1}% · slower than 40 fps {:.1}%",
                k + 1,
                pair[0] + 1,
                pair[1],
                1e3 / mean.max(1e-3),
                low1(part),
                share_over(part, TARGET_35),
                share_over(part, TARGET_40)
            ));
        }
    }
    lines
}

/// The local clock: year, month, day, hour, minute, second, millisecond.
pub(super) fn clock() -> [u16; 7] {
    use windows_sys::Win32::System::SystemInformation::GetLocalTime;
    // SAFETY: plain data, all zeros a valid value; the call fills it.
    let mut t: windows_sys::Win32::Foundation::SYSTEMTIME = unsafe { std::mem::zeroed() };
    // SAFETY: as above.
    unsafe { GetLocalTime(&mut t) };
    [t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, t.wMilliseconds]
}

/// "07:12:05.250".
fn clock_text(c: [u16; 7]) -> String {
    format!("{:02}:{:02}:{:02}.{:03}", c[3], c[4], c[5], c[6])
}

/// "+01:23.4" (minutes and seconds since the start; past an hour, "+1:01:23.4").
fn since_text(seconds: f64) -> String {
    let tenths = (seconds.max(0.0) * 10.0).round() as u64;
    let (h, m, s, t) = (tenths / 36_000, tenths / 600 % 60, tenths / 10 % 60, tenths % 10);
    if h > 0 { format!("+{h}:{m:02}:{s:02}.{t}") } else { format!("+{m:02}:{s:02}.{t}") }
}

/// Draws and dispatches left out so far: no pipeline yet (`crate::pipeline::draws_without_pipeline`)
/// or no run of view slots for a bundle (`crate::draw::promoted::refused_runs`). 2026-12-21.
fn skipped_so_far() -> u64 {
    crate::pipeline::draws_without_pipeline() + crate::draw::promoted::refused_runs()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The III-8 rule's edges, and its summary line (2026-12-07).
    #[test]
    fn a_second_is_read_as_the_plan_says() {
        assert_eq!(bound(96.0, 5.0, 25.0), 0);
        assert_eq!(bound(70.0, 24.0, 25.0), 1);
        assert_eq!(bound(90.0, 24.0, 25.0), 2);
        assert_eq!(bound(70.0, 10.0, 25.0), 2);
        assert_eq!(bound(70.0, 10.0, 0.0), 2);
        assert_eq!(bound_line([0; 3]), None);
        assert_eq!(
            bound_line([3, 1, 0]).as_deref(),
            Some("Bound (the plan's III-8 reading of each second): card 75% · our submit thread 25% · neither alone 0%")
        );
    }

    #[test]
    fn the_stamps_read_as_mudskippers() {
        assert_eq!(clock_text([2026, 12, 1, 7, 2, 5, 25]), "07:02:05.025");
        assert_eq!(since_text(0.0), "+00:00.0");
        assert_eq!(since_text(83.44), "+01:23.4");
        assert_eq!(since_text(3_683.0), "+1:01:23.0");
    }

    #[test]
    fn a_counter_started_again_counts_from_zero() {
        assert_eq!(since(150, 100), 50);
        assert_eq!(since(20, 100), 20);
    }

    #[test]
    fn the_summary_has_mudskippers_lines_and_parts() {
        let frames: Vec<f32> = (0..200).map(|i| if i == 100 { 80.0 } else { 16.0 }).collect();
        let draws = vec![2000; 200];
        let lines = summary(&frames, &draws, &[100], &[String::new(), String::new()], 4.0, 1, 1, &Sums::default());
        assert!(lines[0].starts_with("== Summary: 00:04 recorded · 200 frames shown"));
        assert!(lines[1].starts_with("Frames: mean "));
        assert!(lines.iter().any(|l| l.starts_with("Hitches: 1 (one every 4.0 s) · marks: 1")));
        assert!(lines.iter().any(|l| l.starts_with("Part 1 (frames 1-100)")));
        assert!(lines.iter().any(|l| l.starts_with("Part 2 (frames 101-200)")));
    }

    #[test]
    fn the_timed_tests_parts_are_named_by_its_steps() {
        let frames = vec![16.0f32; 200];
        let draws = vec![2000; 200];
        let names = ["settings as at the start".to_owned(), "Sharpening 0.5 -> 0".to_owned()];
        let lines = summary(&frames, &draws, &[100], &names, 4.0, 0, 1, &Sums::default());
        assert!(lines.iter().any(|l| l.starts_with("Part 1 · settings as at the start (frames 1-100)")));
        assert!(lines.iter().any(|l| l.starts_with("Part 2 · Sharpening 0.5 -> 0 (frames 101-200)")));
    }

    #[test]
    fn the_head_names_the_engine_and_the_cmac_switches() {
        let head = head([2026, 12, 6, 7, 2, 5, 25]);
        assert!(head[0].starts_with("Mudskipper recording · started 2026-12-06 07:02:05.025"));
        assert!(head[0].ends_with(&format!("engine: {}", crate::engine_name())));
        assert!(head.iter().any(|l| l.starts_with("Switches given at launch: ")));
    }

    /// 2026-12-22, one meaning of "1% low": the same frames give the same lows in the recording
    /// (its parts, its summary) and on F3's panels. The recording took the frame at the 99th
    /// percentile: 16 ms here (62.5 fps), where F3 showed the slowest hundredth's 48 ms (20.8).
    #[test]
    fn the_lows_are_the_panels() {
        let frames: Vec<f32> = (0..200).map(|i| if i == 100 { 80.0 } else { 16.0 }).collect();
        let panel = super::super::perf::frame_lows(frames.iter().copied()).expect("200 frames");
        assert_eq!(panel, [48.0, 80.0, 80.0]);
        assert_eq!(low1(&frames), 1e3 / f64::from(panel[0]));
        let lines = summary(&frames, &[], &[], &[], 4.0, 0, 0, &Sums::default());
        let lows = format!("· 1% low {:.1} fps · 0.1% low {:.1} fps ·", 1e3 / f64::from(panel[0]), 1e3 / f64::from(panel[1]));
        assert!(lines[1].contains(&lows), "{}", lines[1]);
        // A part of fewer than 100 frames: its slowest hundredth is one frame, the longest.
        assert_eq!(low1(&frames[90..110]), 12.5);
        assert_eq!(low1(&[]), 0.0);
        // The file says which meaning it has: older files are not comparable.
        assert!(head([2026, 12, 22, 7, 2, 5, 25]).iter().any(|l| l.contains("mean frame time of the slowest 1%")));
    }
}
