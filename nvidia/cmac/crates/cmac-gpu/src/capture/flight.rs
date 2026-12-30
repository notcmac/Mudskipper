//! Pictures at fixed places of a benchmark flight (2026-12-30), so that two settings can be
//! compared at the same spot: `CMAC_FLIGHT_PICTURES=<seconds>` with `CMAC_FLIGHT_PICTURES_DIR=<folder>`.
//!
//! - **When a flight flies:** the scene tool of the launcher's benchmark plays as a mod in this
//!   process and says each step in `scenario.jsonl` in its run's folder (`BENCHMARK_RUN_DIR`): the
//!   passes, the start of each one's measured part with the clock's ticks, and its end. A thread of
//!   ours reads the lines as they come ([`Told`]).
//! - **Which frame:** on a straight route the tool moves the camera steadily from the start to
//!   the end, so a second of the route is a place on it ([`Line`]). The frame taken is the one whose
//!   camera stands nearest to that place, whatever the clock says, so that two flights at different
//!   frame rates show the same view. A frame's camera is read where the title's render thread begins
//!   the frame, and goes with it to its present the way a frame's number does (`crate::reflex`):
//!   [`frame_begins`], [`submit_begins`], [`at_present`]. On a route with bends or a recorded path,
//!   or where the camera is not known, the clock chooses.
//! - **The picture** is a photo's ([`super::photo`]): the frame as it is shown, whole size, after
//!   upscaling and the last pass, without the layer's own panels. The present waits for the card
//!   once; the conversion and the file are a thread's of their own.
//!
//! Cache: NONE.

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R10G10B10A2_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT};

use super::photo::PhotoFrame;

/// How often the scene tool's file is looked at.
const LOOK: Duration = Duration::from_millis(20);
/// A camera further beside the straight route than this is not the flight's (m).
const ASIDE: f64 = 3.0;
/// On a straight route the clock chooses only when a picture is this late (s): the camera is
/// not known, or not on the route.
const PATIENCE: f64 = 0.5;
/// Frames begun and not yet sent that are kept at the most, as `crate::reflex` keeps them.
const POSTED: usize = 4;
/// Where a PNG's first chunk behind its head begins.
const HEAD: usize = 8 + 25;
/// What that chunk begins with in every picture of ours: it tells them from other files.
const MARK: &[u8] = b"Comment\0flight picture";

// ---- what was asked for ------------------------------------------------------

/// Whether pictures of a flight are taken in this run. The first call reads the switches and
/// starts the thread that follows the flight.
pub fn on() -> bool {
    folder().is_some()
}

/// The folder the pictures go to; none unless they were asked for and this is a flight.
fn folder() -> Option<&'static Path> {
    static FOLDER: OnceLock<Option<PathBuf>> = OnceLock::new();
    FOLDER
        .get_or_init(|| {
            let begun = begin(&std::env::var("CMAC_FLIGHT_PICTURES").ok()?);
            begun.unwrap_or_else(|e| {
                tracing::warn!("CMAC_FLIGHT_PICTURES: {e:#}; no picture is taken");
                None
            })
        })
        .as_deref()
}

/// Begins with the switch's `value`: the folder, or none where the value turns it off.
fn begin(value: &str) -> Result<Option<PathBuf>> {
    let seconds = parse_seconds(value)?;
    if seconds.is_empty() {
        return Ok(None);
    }
    let folder = cmac_core::config::env_path("CMAC_FLIGHT_PICTURES_DIR").context("CMAC_FLIGHT_PICTURES_DIR names no folder")?;
    let run = cmac_core::config::env_path("BENCHMARK_RUN_DIR").context("this is no flight of the benchmark's scene tool")?;
    std::fs::create_dir_all(&folder).context("the folder CMAC_FLIGHT_PICTURES_DIR names cannot be made")?;
    tracing::info!(
        "flight pictures: at second {} of each pass, into the folder CMAC_FLIGHT_PICTURES_DIR names. Each one makes a hitch: \
         THE FPS OF THIS FLIGHT DO NOT COUNT",
        list(&seconds)
    );
    std::thread::Builder::new().name("flight pictures".into()).spawn(move || follow(&run, &seconds))?;
    Ok(Some(folder))
}

/// `CMAC_FLIGHT_PICTURES` as seconds in their order, each once; none for a value that turns
/// it off.
fn parse_seconds(value: &str) -> Result<Vec<f64>> {
    if matches!(value.trim().to_ascii_lowercase().as_str(), "" | "0" | "off" | "false" | "no") {
        return Ok(Vec::new());
    }
    let mut seconds = Vec::new();
    for part in value.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        let second = part.parse::<f64>().ok().filter(|s| s.is_finite() && *s >= 0.0);
        seconds.push(second.with_context(|| format!("\"{part}\" is no second"))?);
    }
    seconds.sort_by(f64::total_cmp);
    seconds.dedup();
    Ok(seconds)
}

fn list(seconds: &[f64]) -> String {
    seconds.iter().map(f64::to_string).collect::<Vec<_>>().join(", ")
}

// ---- what the scene tool says ------------------------------------------------

/// A step of the flight, as the scene tool says it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    /// The measured part of a pass begins: the clock's ticks then and in a second, and where.
    Flies { pass: u32, ticks: i64, hz: i64, from: [f64; 3] },
    /// The pass is over, or was broken off.
    Over,
    /// No more passes come.
    Ended,
}

/// The scene tool's lines, taken as they come: a line is read once it is whole.
#[derive(Default)]
struct Told {
    rest: Vec<u8>,
    pass: u32,
}

impl Told {
    fn take(&mut self, more: &[u8]) -> Vec<Step> {
        self.rest.extend_from_slice(more);
        let Some(end) = self.rest.iter().rposition(|&b| b == b'\n') else { return Vec::new() };
        let whole: Vec<u8> = self.rest.drain(..=end).collect();
        String::from_utf8_lossy(&whole).lines().filter_map(|line| self.step(line)).collect()
    }

    fn step(&mut self, line: &str) -> Option<Step> {
        match (word(line, "event")?, word(line, "name")?) {
            ("pass", name) => {
                self.pass = name.parse().ok()?;
                None
            }
            ("phase", "flight") => {
                let from = behind(line, "position")?.strip_prefix('[')?.split(']').next()?;
                let mut from = from.split(',').map(|v| v.trim().parse::<f64>().ok());
                Some(Step::Flies {
                    pass: self.pass.max(1),
                    ticks: number(line, "qpc_ticks")?,
                    hz: number(line, "qpc_hz").filter(|&hz| hz > 0)?,
                    from: [from.next()??, from.next()??, from.next()??],
                })
            }
            ("finish", "session") => Some(Step::Ended),
            ("finish" | "error", _) => Some(Step::Over),
            _ => None,
        }
    }
}

/// What stands behind `key` in a line of the scene tool's.
fn behind<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    line.split_once(&format!("\"{key}\":")).map(|(_, value)| value.trim_start())
}

fn word<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    behind(line, key)?.strip_prefix('"')?.split('"').next()
}

fn number(line: &str, key: &str) -> Option<i64> {
    behind(line, key)?.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()
}

/// Follows the flight whose files are in `run`, to its end.
fn follow(run: &Path, seconds: &[f64]) {
    let path = run.join("scenario.jsonl");
    let (mut file, mut told) = (None, Told::default());
    loop {
        std::thread::sleep(LOOK);
        if file.is_none() {
            file = std::fs::File::open(&path).ok();
        }
        let Some(open) = &mut file else { continue };
        let mut more = Vec::new();
        // (What was read before an error counts: the next look goes on behind it.)
        let _ = open.read_to_end(&mut more);
        for step in told.take(&more) {
            if let Step::Flies { pass, ticks, hz, from } = step {
                let flying = Flying::of(pass, (ticks, hz), from, seconds, |name| std::env::var(format!("BENCHMARK_P{pass}_{name}")).ok());
                tracing::info!(
                    "flight pictures: pass {pass} flies; {} of {} pictures lie in it, chosen by {}",
                    flying.due.len(),
                    seconds.len(),
                    if flying.line.is_some() { "the camera's place on the route" } else { "the clock: the route is no straight line" }
                );
                state().flying = Some(flying);
                continue;
            }
            let over = state().flying.take();
            if let Some(missed) = over.filter(|f| !f.due.is_empty()) {
                tracing::warn!("flight pictures: pass {} is over without the pictures of second {}", missed.pass, list(&missed.due));
            }
            if step == Step::Ended {
                return;
            }
        }
    }
}

// ---- which frame ---------------------------------------------------------------

/// A pass along one straight line, flown steadily: the start, the way to the end, and how long
/// it takes (s). On the ground plane: the camera flies a little above the route.
struct Line {
    from: [f64; 2],
    way: [f64; 2],
    lasts: f64,
}

impl Line {
    /// The line from `from` to `end`, as the scene tool is told it (`x y z`).
    fn of(from: [f64; 3], end: &str, lasts: f64) -> Option<Line> {
        let mut end = end.split_whitespace().map(|v| v.parse::<f64>().ok());
        let way = [end.next()?? - from[0], end.next()?? - from[1]];
        (way[0].hypot(way[1]) > ASIDE).then_some(Line { from: [from[0], from[1]], way, lasts })
    }

    fn metres_a_second(&self) -> f64 {
        self.way[0].hypot(self.way[1]) / self.lasts
    }

    /// The second of the route at which the camera stands at `place`; none beside the route.
    fn second_of(&self, place: [f32; 3]) -> Option<f64> {
        let at = [f64::from(place[0]) - self.from[0], f64::from(place[1]) - self.from[1]];
        let long = self.way[0].hypot(self.way[1]);
        let aside = (at[0] * self.way[1] - at[1] * self.way[0]) / long;
        let along = (at[0] * self.way[0] + at[1] * self.way[1]) / long;
        (aside.abs() <= ASIDE).then_some(along / long * self.lasts)
    }
}

/// A pass being flown.
struct Flying {
    pass: u32,
    /// The clock's ticks at its start, and in a second.
    began: (i64, i64),
    line: Option<Line>,
    /// The seconds still without their picture, in their order.
    due: Vec<f64>,
    /// The second of the route the frame before stood at.
    last: Option<f64>,
}

/// A frame chosen for a picture: its second, and how far past the second's place its camera
/// stands (m), where the place chose it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Chosen {
    second: f64,
    past: Option<f64>,
}

impl Flying {
    /// The pass as the scene tool was told it: `setting` gives a setting of the pass by its name.
    fn of(pass: u32, began: (i64, i64), from: [f64; 3], seconds: &[f64], setting: impl Fn(&str) -> Option<String>) -> Flying {
        let setting = |name| setting(name).filter(|v| !v.trim().is_empty());
        let lasts = setting("SCENARIO_SECONDS").and_then(|v| v.trim().parse::<f64>().ok()).filter(|&s| s > 0.0);
        let bends = setting("FLIGHT_VIA").is_some() || setting("FLIGHT_PATH").is_some();
        let line = setting("FLIGHT_END").zip(lasts).filter(|_| !bends).and_then(|(end, lasts)| Line::of(from, &end, lasts));
        let due = seconds.iter().copied().filter(|&s| lasts.is_none_or(|lasts| s < lasts)).collect();
        Flying { pass, began, line, due, last: None }
    }

    /// Whether the frame now presented is the next picture's: `clock` seconds after the pass
    /// began, its camera at `camera` where that is known.
    fn choose(&mut self, clock: f64, camera: Option<[f32; 3]>) -> Option<Chosen> {
        let second = *self.due.first()?;
        let Some(line) = &self.line else {
            return (clock >= second).then_some(Chosen { second, past: None });
        };
        let Some(at) = camera.and_then(|place| line.second_of(place)) else {
            return (clock >= second + PATIENCE).then_some(Chosen { second, past: None });
        };
        // The next frame goes about as far as this one did: the nearer of the two is taken.
        let step = self.last.replace(at).map_or(0.0, |last| (at - last).clamp(0.0, PATIENCE));
        (at + step / 2.0 >= second).then(|| Chosen { second, past: Some((at - second) * line.metres_a_second()) })
    }
}

/// The frames on their way to a present, and the pass being flown.
#[derive(Default)]
struct State {
    /// The cameras of the frames the render thread began and the submit thread has not.
    posted: VecDeque<Option<[f32; 3]>>,
    /// The camera of the frame the submit thread is in.
    current: Option<[f32; 3]>,
    flying: Option<Flying>,
}

impl State {
    fn frame_begins(&mut self, camera: Option<[f32; 3]>) {
        self.posted.push_back(camera);
        while self.posted.len() > POSTED {
            self.posted.pop_front();
        }
    }

    fn submit_begins(&mut self) {
        self.current = self.posted.pop_front().flatten();
    }
}

fn state() -> MutexGuard<'static, State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    STATE.get_or_init(Mutex::default).lock().unwrap_or_else(PoisonError::into_inner)
}

/// The title's render thread begins a new frame, drawn from `camera` where that is known. For
/// every frame of the run while [`on`], so that each present gets its own.
pub fn frame_begins(camera: Option<[f32; 3]>) {
    state().frame_begins(camera);
}

/// The title's submit thread begins the oldest frame begun, whose present comes next.
pub(crate) fn submit_begins() {
    if on() {
        state().submit_begins();
    }
}

/// Before the present of `frame`: asks for its picture if the flight has come to one.
pub(crate) fn at_present(frame: u64) {
    let Some(folder) = folder() else { return };
    let mut state = state();
    let state = &mut *state;
    let camera = state.current.take();
    let Some(flying) = &mut state.flying else { return };
    let mut now = 0;
    // SAFETY: a valid out pointer.
    unsafe { windows_sys::Win32::System::Performance::QueryPerformanceCounter(&mut now) };
    let clock = (now - flying.began.0) as f64 / flying.began.1 as f64;
    let Some(chosen) = flying.choose(clock, camera) else { return };
    // (A photo of the title's own waits for this frame: the next one is taken.)
    let Ok(receive) = super::photo::next_frame() else { return };
    flying.due.remove(0);
    let taken = Taken { pass: flying.pass, chosen, frame, clock, camera, begun_since: state.posted.len() };
    let write = move || {
        let photo = receive.recv_timeout(Duration::from_secs(5)).context("the frame was not read back");
        match photo.and_then(|photo| taken.save(&photo, folder)) {
            Ok(said) => tracing::info!("flight picture: {said}"),
            Err(e) => tracing::warn!("flight picture: second {} of pass {} was not saved: {e:#}", taken.chosen.second, taken.pass),
        }
    };
    if let Err(e) = std::thread::Builder::new().name("flight picture".into()).spawn(write) {
        tracing::warn!("flight picture: no thread to write it ({e})");
    }
}

// ---- the file --------------------------------------------------------------------

/// A picture on its way to its file.
struct Taken {
    pass: u32,
    chosen: Chosen,
    frame: u64,
    clock: f64,
    camera: Option<[f32; 3]>,
    /// Frames the render thread had begun behind it.
    begun_since: usize,
}

impl Taken {
    fn file_name(&self) -> String {
        format!("pass-{}-second-{:03}.png", self.pass, self.chosen.second)
    }

    /// Writes the picture into `folder`; what the log says of it.
    fn save(&self, photo: &PhotoFrame, folder: &Path) -> Result<String> {
        let size = photo.footprint.Footprint;
        let kind = match size.Format {
            DXGI_FORMAT_R16G16B16A16_FLOAT => bail!("a floating point (HDR) picture has no right place in a PNG"),
            DXGI_FORMAT_R10G10B10A2_UNORM if photo.hdr_paper_white.is_some() => "HDR10 turned into SDR",
            DXGI_FORMAT_R10G10B10A2_UNORM => "10-bit rounded to 8-bit",
            _ => "8-bit",
        };
        let name = self.file_name();
        let camera = self.camera.map_or_else(|| "unknown".to_owned(), |[x, y, z]| format!("{x:.3},{y:.3},{z:.3}"));
        let note = format!("pass={} second={} frame={} clock={:.3} camera={camera}", self.pass, self.chosen.second, self.frame, self.clock);
        write(&folder.join(&name), &marked(photo.png()?, &note))?;
        let by = match self.chosen.past {
            Some(past) => format!("chosen by its place, {past:+.3} m past it"),
            None => "chosen by the clock".to_owned(),
        };
        Ok(format!("{name}: {note}; {by}; {} frames begun behind it; {}x{}, {kind}", self.begun_since, size.Width, size.Height))
    }
}

/// `png` with [`MARK`] and `note` in a text chunk behind its head.
fn marked(mut png: Vec<u8>, note: &str) -> Vec<u8> {
    let mut text = Vec::new();
    super::chunk(&mut text, b"tEXt", &[MARK, b" ", note.as_bytes()].concat());
    png.splice(HEAD..HEAD, text);
    png
}

/// Writes one picture. A file of its name is written over only if it is such a picture.
fn write(path: &Path, png: &[u8]) -> Result<()> {
    match std::fs::OpenOptions::new().write(true).create_new(true).open(path) {
        Ok(mut file) => file.write_all(png)?,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            ensure!(ours(path)?, "a file of its name is there and is no flight picture");
            std::fs::write(path, png)?;
        }
        Err(e) => return Err(e.into()),
    }
    Ok(())
}

/// Whether the file at `path` is a picture [`marked`].
fn ours(path: &Path) -> Result<bool> {
    let mut head = Vec::new();
    std::fs::File::open(path)?.take((HEAD + 8 + MARK.len()) as u64).read_to_end(&mut head)?;
    Ok(head.starts_with(b"\x89PNG\r\n\x1a\n") && head.get(HEAD + 4..HEAD + 8) == Some(b"tEXt") && head.ends_with(MARK))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pass of 60 s along a straight line of 300 m, as the scene tool is told it.
    fn setting(name: &str) -> Option<String> {
        Some(match name {
            "SCENARIO_SECONDS" => "60",
            "FLIGHT_END" => "180.0 240.0 9.0",
            "FLIGHT_VIA" => "",
            _ => return None,
        })
        .map(str::to_owned)
    }

    fn flying(seconds: &[f64], setting: impl Fn(&str) -> Option<String>) -> Flying {
        Flying::of(1, (0, 1), [0.0, 0.0, 9.9], seconds, setting)
    }

    /// The camera of [`setting`]'s pass at the second `s` of its route.
    fn camera(s: f64) -> Option<[f32; 3]> {
        Some([(3.0 * s) as f32, (4.0 * s) as f32, 10.5])
    }

    #[test]
    fn seconds_are_read_sorted_and_each_once() {
        assert_eq!(parse_seconds(" 40, 10,20.5 ,10,").unwrap(), [10.0, 20.5, 40.0]);
        assert_eq!(parse_seconds("0,5").unwrap(), [0.0, 5.0], "second 0 is one beside another");
        for off in ["", " ", "0", "off", "No"] {
            assert!(parse_seconds(off).unwrap().is_empty(), "{off:?}");
        }
        for wrong in ["10,x", "-1", "nan", "10;20", "inf"] {
            assert!(parse_seconds(wrong).is_err(), "{wrong:?}");
        }
    }

    #[test]
    fn the_scene_tools_lines_are_read_once_they_are_whole() {
        let mut told = Told::default();
        let pass = "{\"event\":\"pass\",\"name\":\"2\",\"qpc_ticks\":5,\"qpc_hz\":10,\"position\":[1.0,2.0,3.0],\"hour\":-1}\n";
        let flight = "{\"event\":\"phase\",\"name\":\"flight\",\"qpc_ticks\":10955032471567,\"qpc_hz\":10000000,\
                      \"position\":[-765.2450,-810.4820,16.7620],\"yaw_deg\":0.000,\"hour\":12}\n";
        let warm = flight.replace("flight", "warmup");
        assert!(told.take(pass.as_bytes()).is_empty());
        assert!(told.take(warm.as_bytes()).is_empty(), "the warm-up is not measured");
        let (first, second) = flight.as_bytes().split_at(70);
        assert!(told.take(first).is_empty(), "half a line");
        let flies = Step::Flies { pass: 2, ticks: 10_955_032_471_567, hz: 10_000_000, from: [-765.245, -810.482, 16.762] };
        assert_eq!(told.take(second), [flies]);
        let end = concat!(
            "{\"event\":\"checkpoint\",\"name\":\"half\",\"qpc_ticks\":1}\n",
            "{\"event\":\"finish\",\"name\":\"flyover\",\"qpc_ticks\":2}\n",
            "not a line of the tool's\n",
            "{\"event\":\"finish\",\"name\":\"session\",\"qpc_ticks\":3}\n",
        );
        assert_eq!(told.take(end.as_bytes()), [Step::Over, Step::Ended]);
    }

    /// Two flights at different frame rates and with different ways to the screen: the frame of
    /// each picture stands within half a frame's way of the second's place.
    #[test]
    fn the_place_chooses_the_same_view_at_any_frame_rate() {
        for (fps, late) in [(40.0, 0.09), (57.0, 0.06), (143.0, 0.01)] {
            let mut flight = flying(&[10.0, 20.0, 40.0], setting);
            let mut taken = Vec::new();
            for frame in 0..(60.0 * fps) as u32 {
                let drawn = 0.004 + f64::from(frame) / fps;
                if let Some(chosen) = flight.choose(drawn + late, camera(drawn)) {
                    flight.due.remove(0);
                    let past = chosen.past.expect("chosen by its place");
                    assert!((past - (drawn - chosen.second) * 5.0).abs() < 1e-3);
                    assert!(past.abs() <= 5.0 / fps / 2.0 + 1e-3, "{past} m at {fps} fps");
                    taken.push(chosen.second);
                }
            }
            assert_eq!(taken, [10.0, 20.0, 40.0]);
        }
    }

    #[test]
    fn the_clock_chooses_where_the_place_cannot() {
        // A straight route, the camera not known or somewhere else: a little later, by the clock.
        for elsewhere in [None, Some([500.0, -500.0, 0.0])] {
            let mut flight = flying(&[10.0], setting);
            assert_eq!(flight.choose(10.4, elsewhere), None);
            assert_eq!(flight.choose(10.5, elsewhere), Some(Chosen { second: 10.0, past: None }));
        }
        // A recorded path or bends: by the clock at once, whatever the camera.
        for bend in ["FLIGHT_VIA", "FLIGHT_PATH"] {
            let mut flight = flying(&[10.0], |name| if name == bend { Some("1 2 3".to_owned()) } else { setting(name) });
            assert_eq!(flight.choose(9.99, camera(12.0)), None);
            assert_eq!(flight.choose(10.0, camera(12.0)), Some(Chosen { second: 10.0, past: None }));
        }
    }

    #[test]
    fn seconds_behind_the_end_of_a_pass_are_left_out() {
        assert_eq!(flying(&[59.0, 60.0, 90.0], setting).due, [59.0]);
        let unknown = flying(&[59.0, 90.0], |_| None);
        assert!(unknown.line.is_none());
        assert_eq!(unknown.due, [59.0, 90.0]);
    }

    /// The render thread is a frame or two ahead of the submit thread: each present still gets
    /// the camera of its own frame.
    #[test]
    fn a_frames_camera_goes_with_it_to_its_present() {
        let at = |n: f32| Some([n, 0.0, 0.0]);
        let mut state = State::default();
        state.frame_begins(at(1.0));
        state.frame_begins(at(2.0));
        state.submit_begins();
        assert_eq!(state.current.take(), at(1.0));
        state.frame_begins(None);
        state.submit_begins();
        assert_eq!(state.current.take(), at(2.0));
        state.submit_begins();
        assert_eq!(state.current.take(), None, "a frame without a camera");
        state.submit_begins();
        assert_eq!(state.current.take(), None, "a frame nobody began");
        for n in 0..10u8 {
            state.frame_begins(at(f32::from(n)));
        }
        assert_eq!(state.posted.len(), POSTED);
    }

    #[test]
    fn a_picture_never_writes_over_another_file() {
        let png = |shade: u8| {
            let rows = super::super::png_rows(2, 1, 8, &[shade; 8], 1, 4, |p| [p[0], p[1], p[2]]).unwrap();
            marked(rows.encode().unwrap(), "pass=1 second=10")
        };
        let (first, second) = (png(1), png(200));
        assert_eq!(&first[12..16], b"IHDR");
        assert_eq!(&first[HEAD + 4..HEAD + 8], b"tEXt");
        let text = u32::from_be_bytes(first[HEAD..HEAD + 4].try_into().unwrap()) as usize;
        assert_eq!(&first[HEAD + 8..HEAD + 8 + text], b"Comment\0flight picture pass=1 second=10");
        assert_eq!(&first[HEAD + 12 + text + 4..][..4], b"IDAT");

        // (A folder with spaces, which already holds other files.)
        let folder = std::env::temp_dir().join(format!("cmac flight pictures {}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let taken = |second| Taken { pass: 1, chosen: Chosen { second, past: None }, frame: 1, clock: second, camera: None, begun_since: 0 };
        assert_eq!(taken(10.0).file_name(), "pass-1-second-010.png");
        assert_eq!(taken(10.5).file_name(), "pass-1-second-10.5.png");
        let (mine, other) = (folder.join(taken(10.0).file_name()), folder.join(taken(20.0).file_name()));
        std::fs::write(&other, b"\x89PNG\r\n\x1a\nsomebody else's").unwrap();
        write(&mine, &first).unwrap();
        write(&mine, &second).unwrap();
        assert_eq!(std::fs::read(&mine).unwrap(), second, "a picture of ours is written anew");
        assert!(write(&other, &first).is_err());
        assert_eq!(std::fs::read(&other).unwrap(), b"\x89PNG\r\n\x1a\nsomebody else's");
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
