//! Recommended settings for lower-end PCs, offered on the PC Checks page
//! (2026-12-11, the user: "add the recommended setting button (for lower end
//! PC's) in the PC checks, not as a like notification but as a recommendation
//! for lower end PC's, make the recommendation button do the same as
//! larpcity does so they can turn it on via the launcher").
//!
//! The proposal is cmac's own: its "Recommended settings for your PC"
//! (`nvidia/cmac/docs/recommended-settings.md`, `cmac-hle`
//! `settings/recommend.rs`), a table by the card's kind and memory that cmac
//! built from the LarpCity community's settings-by-spec forum, where players
//! post the settings and frame rates their hardware gets, and from cmac's
//! own measurements. Credit for the table goes to cmac (CNF-Larp,
//! GPL-3.0-or-later) and to the players who wrote those reports. The
//! launcher asks the cmac program it carries (`cmac.exe recommend --json`,
//! [`look`]) rather than copying the table, so the lines, their guards and
//! their reasons are exactly cmac's; what the launcher writes itself at
//! every start is given to it as `--now`.
//!
//! Never automatic (the project's rule: nothing lowers settings by the
//! card's size by itself): the page shows every line, what is set now, what
//! is proposed and why, and only the player's Apply changes anything
//! ([`apply_to_choices`], [`apply_to_cmac`]). Applied, a setting the
//! launcher owns (the upscaler's mode, the output size, frame generation,
//! the console) goes into the launcher's own choices, so the Settings page
//! shows it and the next Play writes it; any other goes into cmac's own
//! files, as cmac's own apply does. On Mudskipper's own engine (an AMD card
//! that did not choose CMAC) only what the launcher's settings can say is
//! applied; the rest is shown as CMAC's alone.

use std::io::Read as _;
use std::path::Path;
use std::process::Stdio;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::HWND;

use super::choices::{Choices, OUTPUTS, PROFILES, profiles_for};

/// How long cmac may take to answer before it is stopped (2026-12-11): it
/// reads the card, the memory and the display and prints a line, about a
/// second; a first start of the program may take longer.
const TIMEOUT: Duration = Duration::from_secs(20);

/// Where cmac keeps a line's key: its `settings.ini` or its menu's own file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Place {
    Settings,
    Menu,
}

/// One line that would change something: the key, what is set now and what
/// is proposed (cmac's words), the reason's message key (cmac's,
/// `recommend.why.*`) and cmac's own text for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Line {
    pub(super) place: Place,
    pub(super) key: String,
    pub(super) from: String,
    pub(super) to: String,
    pub(super) why: String,
    pub(super) reason: String,
}

/// What cmac proposed for this PC: its card and memory, and the lines that
/// differ from what is set now (none: nothing to change).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Proposal {
    pub(super) gpu: String,
    pub(super) vram_mb: u64,
    pub(super) lines: Vec<Line>,
}

/// Where a line goes when it is applied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Goes {
    /// The launcher's own choices (the Settings page), written at every Play.
    Launcher,
    /// Cmac's own files (its in-game menu's settings).
    Cmac,
    /// Nowhere: CMAC's alone, and Mudskipper's own engine plays.
    CmacOnly,
}

/// The review on the page: the proposal, and whether cmac played with the
/// choices it was asked for (which decides where each line goes).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Review {
    pub(super) proposal: Proposal,
    pub(super) cmac: bool,
}

impl Review {
    /// Where `line` goes.
    pub(super) fn goes(&self, line: &Line) -> Goes {
        goes(self.cmac, &line.key)
    }

    /// The lines Apply changes (not CMAC's alone on Mudskipper's engine).
    pub(super) fn applicable(&self) -> usize {
        self.proposal.lines.iter().filter(|l| self.goes(l) != Goes::CmacOnly).count()
    }
}

/// Why no proposal could be read: said plainly on the page's card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Failure {
    /// Cmac's program is not there or could not be unpacked.
    Missing,
    /// It did not answer within [`TIMEOUT`].
    Timeout,
    /// It answered with an error, or with nothing readable.
    Failed,
}

/// The page's view: a look running, the last one's failure, the review open,
/// and what the last Apply came to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Rec {
    pub(super) looking: bool,
    pub(super) failed: Option<Failure>,
    pub(super) review: Option<Review>,
    /// What Apply did (`true`: all of it), for the card to say.
    pub(super) said: Option<(bool, String)>,
}

static REC: Mutex<Rec> = Mutex::new(Rec { looking: false, failed: None, review: None, said: None });

fn cache() -> std::sync::MutexGuard<'static, Rec> {
    REC.lock().unwrap_or_else(|e| e.into_inner())
}

/// The page's view now; never blocks for long (the window asks at every paint).
pub(super) fn state() -> Rec {
    cache().clone()
}

/// Closes the review without changing anything (Cancel, Close).
pub(super) fn close() {
    cache().review = None;
}

/// Where a line for `key` goes when cmac plays (`cmac`) or Mudskipper's own
/// engine does: the console, the output size, the upscaler's mode and frame
/// generation are the launcher's own choices ([`super::cmac::RECOMMEND_OWN`]);
/// on Mudskipper's engine the console stays CMAC's (its Series S turns the
/// upscaler off there, which the table's lines do not mean), and any other
/// line is cmac's own file's.
fn goes(cmac: bool, key: &str) -> Goes {
    match key {
        "console" if cmac => Goes::Launcher,
        k if super::cmac::RECOMMEND_OWN.contains(&k) => Goes::Launcher,
        _ if cmac => Goes::Cmac,
        _ => Goes::CmacOnly,
    }
}

/// The `--now` pairs where Mudskipper's own engine plays with `c`: the
/// output size, the upscaler's mode and frame generation as its next run
/// has them, in cmac's words, and the console.
fn mudskipper_now(c: &Choices) -> Vec<(String, String)> {
    let upscales = c.fsr != 0 && !c.series_s;
    let mode = if upscales { PROFILES[c.fsr.min(PROFILES.len() - 1)].0.replace('_', " ") } else { "off".to_owned() };
    let framegen = if upscales && c.framegen { format!("{}x", c.framegen_times.clamp(2, 4)) } else { "off".to_owned() };
    vec![
        ("resolution".to_owned(), OUTPUTS[c.output_in_effect().min(OUTPUTS.len() - 1)].0.to_owned()),
        ("upscaler_mode".to_owned(), mode),
        ("frame_generation".to_owned(), framegen),
        ("console".to_owned(), if c.series_s { "series-s" } else { "series-x" }.to_owned()),
    ]
}

/// Posts `window::REFRESH`, so the window paints what was found.
fn refresh(window: usize) {
    if window != 0 {
        // SAFETY: a message posted to a window handle; Windows refuses a dead one.
        unsafe { windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(window as HWND, super::window::REFRESH, 0, 0) };
    }
}

/// Asks cmac for its proposal for this PC and the choices `c` on a worker
/// thread, and opens the review with it (or says why not) when it answers;
/// posts `window::REFRESH` then. Nothing is changed. Ignored while a look
/// is already running.
pub(super) fn look(window: HWND, c: &Choices) {
    {
        let mut r = cache();
        if r.looking {
            return;
        }
        *r = Rec { looking: true, ..Rec::default() };
    }
    let (target, c) = (window as usize, c.clone());
    let started = std::thread::Builder::new().name("recommend".to_owned()).spawn(move || {
        let cmac = super::cmac::chosen(&c);
        let found = ask(&c, cmac);
        {
            let mut r = cache();
            r.looking = false;
            match found {
                Ok(proposal) => r.review = Some(Review { proposal, cmac }),
                Err(why) => r.failed = Some(why),
            }
        }
        refresh(target);
    });
    if started.is_err() {
        *cache() = Rec { failed: Some(Failure::Failed), ..Rec::default() };
    }
}

/// Cmac's answer for `c`, cmac playing (`cmac`) or not: its program run with
/// [`TIMEOUT`], its one line of JSON read ([`parse`]).
fn ask(c: &Choices, cmac: bool) -> Result<Proposal, Failure> {
    let home = super::home().map_err(|_| Failure::Failed)?;
    let engine = super::cmac::find(&super::here()).map_err(|why| {
        tracing::warn!("recommended settings: the CMAC engine not found: {why}");
        Failure::Missing
    })?;
    let now = if cmac { super::cmac::recommend_now(c, &home) } else { mudskipper_now(c) };
    let mut cmd = super::cmac::recommend_command(&engine, c, &home, &now);
    cmd.stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = cmd.spawn().map_err(|e| {
        tracing::warn!("recommended settings: CMAC could not be started: {e}");
        Failure::Failed
    })?;
    // Its output is read beside the wait, so a full pipe never holds it.
    let mut out = child.stdout.take();
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(out) = out.as_mut() {
            let _ = out.read_to_end(&mut bytes);
        }
        String::from_utf8_lossy(&bytes).into_owned()
    });
    let deadline = Instant::now() + TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let text = reader.join().unwrap_or_default();
    let Some(status) = status else {
        tracing::warn!("recommended settings: CMAC did not answer in {} s", TIMEOUT.as_secs());
        return Err(Failure::Timeout);
    };
    if !status.success() {
        tracing::warn!("recommended settings: CMAC ended with {status}");
        return Err(Failure::Failed);
    }
    parse(&text).map_err(|e| {
        tracing::warn!("recommended settings: CMAC's answer not read: {e:#}");
        Failure::Failed
    })
}

/// Cmac's `recommend --json` output: its last line that is a JSON object
/// (2026-12-11; cmac's log goes to its error output, but a stray line before
/// it is passed over).
pub(super) fn parse(text: &str) -> anyhow::Result<Proposal> {
    use super::update::json;
    let line = text.lines().rev().map(str::trim).find(|l| l.starts_with('{')).ok_or_else(|| anyhow::anyhow!("no JSON line"))?;
    let all = json::parse(line)?;
    let version = all.get("version").and_then(json::Json::number).unwrap_or(0.0);
    anyhow::ensure!(version == 1.0, "version {version}, not 1");
    let hardware = all.get("hardware");
    let text_of = |v: &json::Json, key: &str| v.get(key).and_then(json::Json::text).unwrap_or_default().to_owned();
    let mut lines = Vec::new();
    for c in all.get("changes").map(json::Json::items).unwrap_or_default() {
        let place = match c.get("place").and_then(json::Json::text) {
            Some("settings") => Place::Settings,
            Some("menu") => Place::Menu,
            other => anyhow::bail!("a change kept in {other:?}"),
        };
        let line = Line { place, key: text_of(c, "key"), from: text_of(c, "from"), to: text_of(c, "to"), why: text_of(c, "why"), reason: text_of(c, "reason") };
        anyhow::ensure!(!line.key.is_empty() && !line.to.is_empty(), "a change without a key or a value");
        lines.push(line);
    }
    Ok(Proposal {
        gpu: hardware.map(|h| text_of(h, "gpu")).unwrap_or_default(),
        vram_mb: hardware.and_then(|h| h.get("vram_mb")).and_then(json::Json::number).map_or(0, |n| n.max(0.0) as u64),
        lines,
    })
}

/// Puts `value` (cmac's word) for `key` into the launcher's choices `c`:
/// the console, the output size, the upscaler's mode (one the engine
/// offers) or frame generation. Whether it could.
fn set_choice(c: &mut Choices, key: &str, value: &str) -> bool {
    match key {
        "console" => {
            c.series_s = value == "series-s";
            true
        }
        "resolution" => match OUTPUTS.iter().position(|(size, _)| *size == value) {
            Some(at) => {
                c.output = at;
                true
            }
            None => false,
        },
        "upscaler_mode" => {
            let name = value.replace(' ', "_");
            match PROFILES.iter().position(|(n, _)| *n == name).filter(|&at| at > 0 && at < profiles_for(c)) {
                Some(at) => {
                    c.fsr = at;
                    true
                }
                None => false,
            }
        }
        "frame_generation" => match value {
            "off" => {
                c.framegen = false;
                true
            }
            v => match v.strip_suffix('x').and_then(|n| n.parse::<u8>().ok()).filter(|n| (2..=4).contains(n)) {
                Some(times) => {
                    c.framegen = true;
                    // (2x to 4x, as its row has it: cmac on an AMD card's 2x
                    // cap went with CMAC for AMD, 2026-12-11.)
                    c.framegen_times = times;
                    true
                }
                None => false,
            },
        },
        _ => false,
    }
}

/// Applies the review's lines the launcher owns to its choices `c`: the
/// keys applied, in the review's order.
pub(super) fn apply_to_choices(c: &mut Choices, review: &Review) -> Vec<String> {
    review
        .proposal
        .lines
        .iter()
        .filter(|l| review.goes(l) == Goes::Launcher)
        .filter(|l| set_choice(c, &l.key, &l.to))
        .map(|l| l.key.clone())
        .collect()
}

/// Writes the review's lines for cmac's own files (where cmac plays), and
/// has the next Play write the launcher's own `applied` keys into cmac's
/// files even where the F1 menu had changed them: the number of lines
/// written there, or why not.
pub(super) fn apply_to_cmac(c: &Choices, home: &Path, review: &Review, applied: &[String]) -> Result<usize, String> {
    if !review.cmac {
        return Ok(0);
    }
    let own: Vec<&str> = applied.iter().map(String::as_str).filter(|k| super::cmac::RECOMMEND_OWN.contains(k)).collect();
    super::cmac::forget_written(home, &own).map_err(|e| e.to_string())?;
    let lines: Vec<(bool, String, String)> =
        review.proposal.lines.iter().filter(|l| review.goes(l) == Goes::Cmac).map(|l| (l.place == Place::Menu, l.key.clone(), l.to.clone())).collect();
    super::cmac::write_recommended(c, home, &lines)
}

/// The review is over: it closes, and the card says what Apply came to.
pub(super) fn applied(ok: bool, text: String) {
    let mut r = cache();
    r.review = None;
    r.said = Some((ok, text));
}

/// For the pictures (tests only): the card and the review in the page's
/// sample `n` for the choices `c`: 0 to 4, the card as it first stands;
/// 5, the review with lines (an 8 GB card's: the console, the output, the
/// upscaler's mode and the streaming budget); 6, the review with nothing to
/// change; 7, the card when cmac could not be read; 8, after Apply.
#[cfg(test)]
pub(super) fn sample(c: &Choices, n: u32) -> Rec {
    let line = |place, key: &str, from: &str, to: &str, why: &str| Line { place, key: key.to_owned(), from: from.to_owned(), to: to.to_owned(), why: format!("recommend.why.{why}"), reason: String::new() };
    let cmac = super::cmac::chosen(c);
    let review = |lines| Some(Review { proposal: Proposal { gpu: "NVIDIA GeForce RTX 4060".to_owned(), vram_mb: 8188, lines }, cmac });
    match n {
        5 => Rec {
            review: review(vec![
                line(Place::Menu, "console", "series-x", "series-s", "console_s"),
                line(Place::Settings, "resolution", "3840x2160", "1920x1080", "resolution_1080"),
                line(Place::Settings, "upscaler_mode", "performance", "balanced", "mode_balanced"),
                line(Place::Menu, "stream_budget", "4000", "default", "stream_default"),
            ]),
            ..Rec::default()
        },
        6 => Rec { review: review(Vec::new()), ..Rec::default() },
        7 => Rec { failed: Some(Failure::Missing), ..Rec::default() },
        8 => Rec { said: Some((true, mudskipper_core::i18n::format("launcher.recommend.applied_many", &[&3]))), ..Rec::default() },
        _ => Rec::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launcher::choices::Maker;

    /// Cmac's line, as `cmac recommend --json` prints it (2026-12-11).
    const ANSWER: &str = concat!(
        "{\"version\":1,\"hardware\":{\"line\":\"NVIDIA GeForce RTX 4060, 8 GB \u{b7} 32 GB RAM\",\"gpu\":\"NVIDIA GeForce RTX 4060\",\"vram_mb\":8188,",
        "\"ram_gb\":32,\"threads\":16,\"os\":\"Windows 11\",\"display\":\"2560x1440\"},\"family\":\"Rtx40\",\"tier\":\"Gb8\",\"settings\":null,",
        "\"changes\":[{\"place\":\"menu\",\"key\":\"console\",\"from\":\"series-x\",\"to\":\"series-s\",\"why\":\"recommend.why.console_s\",\"reason\":\"r\",\"evidence\":\"e\"},",
        "{\"place\":\"settings\",\"key\":\"upscaler_mode\",\"from\":\"performance\",\"to\":\"balanced\",\"why\":\"recommend.why.mode_balanced\",\"reason\":\"r\",\"evidence\":\"e\"},",
        "{\"place\":\"menu\",\"key\":\"stream_budget\",\"from\":\"4000\",\"to\":\"default\",\"why\":\"recommend.why.stream_default\",\"reason\":\"r\",\"evidence\":\"e\"}],",
        "\"advice\":[\"a\"],\"applied\":null}"
    );

    #[test]
    fn cmacs_answer_is_read() {
        // (A stray line before it is passed over.)
        let p = parse(&format!("settings       loaded\n{ANSWER}\n")).expect("read");
        assert_eq!((p.gpu.as_str(), p.vram_mb), ("NVIDIA GeForce RTX 4060", 8188));
        let keys: Vec<&str> = p.lines.iter().map(|l| l.key.as_str()).collect();
        assert_eq!(keys, ["console", "upscaler_mode", "stream_budget"]);
        assert_eq!((p.lines[0].place, p.lines[0].from.as_str(), p.lines[0].to.as_str()), (Place::Menu, "series-x", "series-s"));
        assert_eq!(p.lines[1].why, "recommend.why.mode_balanced");
        // Nothing, another version, or a change kept elsewhere: not read.
        assert!(parse("").is_err());
        assert!(parse(&ANSWER.replace("\"version\":1", "\"version\":2")).is_err());
        assert!(parse(&ANSWER.replace("\"place\":\"menu\"", "\"place\":\"elsewhere\"")).is_err());
        // Nothing to change.
        let none = parse("{\"version\":1,\"hardware\":{\"gpu\":\"x\",\"vram_mb\":16000},\"changes\":[],\"advice\":[],\"applied\":null}").expect("read");
        assert!(none.lines.is_empty());
    }

    /// Where cmac plays, the console, the output, the mode and frame
    /// generation go into the launcher's own choices and the rest into
    /// cmac's files; on Mudskipper's own engine the launcher's own three
    /// (not the console) and nothing else.
    #[test]
    fn each_line_goes_where_the_engine_reads_it() {
        for key in ["console", "resolution", "upscaler_mode", "frame_generation"] {
            assert_eq!(goes(true, key), Goes::Launcher, "{key}");
        }
        for key in ["stream_budget", "card_budget", "global_illumination_quality"] {
            assert_eq!(goes(true, key), Goes::Cmac, "{key}");
            assert_eq!(goes(false, key), Goes::CmacOnly, "{key}");
        }
        assert_eq!(goes(false, "console"), Goes::CmacOnly);
        for key in ["resolution", "upscaler_mode", "frame_generation"] {
            assert_eq!(goes(false, key), Goes::Launcher, "{key}");
        }
    }

    /// Applied, the launcher's choices take cmac's words: Series S, 1080p,
    /// balanced, 2x; a mode the engine does not offer is left alone.
    #[test]
    fn applying_sets_the_launchers_own_choices() {
        let mut nv = Choices { maker: Maker::NvidiaRtx, fsr: 3, output: 0, framegen: false, ..Choices::default() };
        let p = parse(ANSWER).expect("read");
        let mut lines = p.lines.clone();
        lines.push(Line { place: Place::Settings, key: "resolution".into(), from: "3840x2160".into(), to: "1920x1080".into(), why: String::new(), reason: String::new() });
        lines.push(Line { place: Place::Settings, key: "frame_generation".into(), from: "off".into(), to: "2x".into(), why: String::new(), reason: String::new() });
        let review = Review { proposal: Proposal { lines, ..p }, cmac: true };
        let applied = apply_to_choices(&mut nv, &review);
        assert_eq!(applied, ["console", "upscaler_mode", "resolution", "frame_generation"]);
        assert!(nv.series_s && nv.framegen && nv.framegen_times == 2);
        assert_eq!((PROFILES[nv.fsr].0, OUTPUTS[nv.output].0), ("balanced", "1920x1080"));
        assert_eq!(review.applicable(), 5);
        // Mudskipper's own engine: the console and the streaming budget are
        // CMAC's alone; its upscaler list has no Native AA.
        let mut amd = Choices { maker: Maker::Amd, fsr: 3, ..Choices::default() };
        let mudskipper = Review { cmac: false, ..review.clone() };
        let applied = apply_to_choices(&mut amd, &mudskipper);
        assert_eq!(applied, ["upscaler_mode", "resolution", "frame_generation"]);
        assert!(!amd.series_s);
        assert_eq!(mudskipper.applicable(), 3);
        assert!(!set_choice(&mut amd, "upscaler_mode", "native"));
        assert!(!set_choice(&mut amd, "frame_generation", "9x"));
        assert!(!set_choice(&mut amd, "texture_detail", "1 level down"));
    }

    /// Mudskipper's own engine gives cmac what its next run has, in cmac's
    /// words.
    #[test]
    fn mudskipper_tells_cmac_its_own_values() {
        let c = Choices { maker: Maker::Amd, fsr: 2, output: 3, framegen: true, framegen_times: 2, ..Choices::default() };
        let now = mudskipper_now(&c);
        let value = |key: &str| now.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str());
        assert_eq!(value("resolution"), Some("3840x2160"));
        assert_eq!(value("upscaler_mode"), Some("balanced"));
        assert_eq!(value("frame_generation"), Some("2x"));
        assert_eq!(value("console"), Some("series-x"));
        let off = mudskipper_now(&Choices { fsr: 0, ..c });
        assert_eq!(off.iter().find(|(k, _)| k == "upscaler_mode").map(|(_, v)| v.as_str()), Some("off"));
    }

    /// Cmac's lines for its own files are written into the title's files as
    /// its own apply writes them, the other lines kept; no title folder is
    /// made where there is none.
    #[test]
    fn cmacs_own_lines_reach_its_files() {
        let home = tempfile::tempdir().expect("a scratch folder");
        // (The one settings store off whatever this PC's switches say, so
        // the test never writes the real one.)
        let c = Choices { maker: Maker::NvidiaRtx, extra: "CMAC_SETTINGS_STORE=0".to_owned(), ..Choices::default() };
        let lines = vec![(true, "stream_budget".to_owned(), "default".to_owned()), (false, "global_illumination_quality".to_owned(), "high".to_owned())];
        assert_eq!(super::super::cmac::write_recommended(&c, home.path(), &lines), Ok(0));
        assert!(!home.path().join("cmac").join("data").exists());
        let title = home.path().join("cmac").join("data").join("0000ABCD");
        std::fs::create_dir_all(&title).expect("a title folder");
        std::fs::write(title.join("settings.ini"), "[picture]\r\nreflex = on\r\nglobal_illumination_quality = ultra\r\n").expect("written");
        std::fs::write(title.join("menu_style.ini"), "stream_budget = 4000\nstyle = new\n").expect("written");
        assert_eq!(super::super::cmac::write_recommended(&c, home.path(), &lines), Ok(2));
        let settings = std::fs::read_to_string(title.join("settings.ini")).unwrap_or_default();
        let menu = std::fs::read_to_string(title.join("menu_style.ini")).unwrap_or_default();
        assert!(settings.contains("global_illumination_quality = high") && settings.contains("reflex = on"), "{settings}");
        assert!(!menu.contains("stream_budget") && menu.contains("style = new"), "{menu}");
    }
}
