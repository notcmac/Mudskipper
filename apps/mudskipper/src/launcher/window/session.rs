//! The last session's card on Home (2026-12-18, the launcher revamp): when
//! the game was last played from here, for how long, its average frame rate
//! and its slowest 5%, read from that run's own output in the launcher's
//! logs folder (`run-<date>_<time>-play.txt`). Both engines write the same
//! stats line there every five seconds (`crate::support::stats`: "X fps, Y
//! ms/frame ..."), so the numbers are the engine's own, averaged over five
//! seconds each: the slowest 5% is of those five-second averages, never
//! called a "1% low", which would need each frame's time (only the NVIDIA
//! engine logs that). A run too short to say anything (under half a minute
//! of readings) shows no card; the slowest 5% needs two minutes. Only play
//! counts, not menus, pauses or loading screens (2026-12-19, [`of_log`]).
//!
//! Read off the window's thread, once as the window opens and after each
//! Play; the card draws what was read. The same read keeps the run's peak
//! memory for the memory bar's `Last run` badge (vodka 0.8.0's launcher,
//! 2026-12-19): both engines say a `peak memory:` line when it grows
//! (`peakmem` in each), so the launcher asks nothing during play.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW;

/// What the card says under its figures, and the sessions' history (2026-12-22).
pub(super) mod recap;

/// What the card shows.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Session {
    /// The run's local date and time, `YYYY-MM-DD HH:MM`.
    pub(super) began: String,
    /// From its first line to its last, in seconds.
    pub(super) seconds: i64,
    /// Its play's frames over its play's time ([`of_log`]).
    pub(super) average: f64,
    /// The same with the frames frame generation added, where it ran for most of the
    /// play (2026-12-21, the owner took the drawn rate for a wrong one).
    pub(super) shown: Option<f64>,
    /// The 5th percentile of the play's five-second rates, where there are enough.
    pub(super) low: Option<f64>,
}

/// The fewest readings for a card (half a minute), and for the slowest 5%
/// (two minutes).
const LEAST: usize = 6;
const LEAST_LOW: usize = 24;

static LAST: Mutex<Option<Session>> = Mutex::new(None);

/// The most memory the last run held, in MB: the card's own, then the PC's.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Peak {
    pub(super) card_mb: u64,
    pub(super) pc_mb: u64,
}

static PEAK: Mutex<Option<Peak>> = Mutex::new(None);

/// How a run's output says which of Home's three choices of the picture it was played with
/// (2026-12-23, `profiles::look_word`; the launcher's own line, above the engine's).
pub(super) const PICTURE: &str = "picture        ";

/// Fewer drawn frames a second than this, with the graphics card the limit: the next faster
/// choice is offered. This many or more, and the slowest 5% at [`ROOM_LOW`]: the next better one.
const TOO_SLOW: f64 = 40.0;
const ROOM: f64 = 75.0;
const ROOM_LOW: f64 = 50.0;

/// The last session with one of Home's choices ([`super::profiles::LOOKS`]): how fast it ran.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Played {
    pub(super) look: usize,
    /// Drawn frames a second, never the ones frame generation adds.
    pub(super) average: f64,
    pub(super) low: Option<f64>,
    /// The graphics card was the limit most of the time.
    pub(super) card: bool,
}

impl Played {
    /// The choice to offer while `now` is in use: a step faster, a step better, or none. None
    /// either where it was played with another one: how this one runs is not known then.
    pub(super) fn offer(self, now: usize) -> Option<usize> {
        if self.look != now {
            return None;
        }
        let room = self.average >= ROOM && self.low.is_some_and(|low| low >= ROOM_LOW);
        match now {
            1.. if self.card && self.average < TOO_SLOW => Some(now - 1),
            _ if room && now + 1 < super::profiles::LOOKS.len() => Some(now + 1),
            _ => None,
        }
    }
}

static PLAYED: Mutex<Option<Played>> = Mutex::new(None);

/// [`Played`] as last read; `None` where its output does not say what was chosen.
pub(super) fn played() -> Option<Played> {
    *PLAYED.lock().unwrap_or_else(|e| e.into_inner())
}

/// [`Played`] of a run's output `log` with its session `s`.
fn played_of(log: &str, s: &Session, card: bool) -> Option<Played> {
    // (The launcher's lines come first.)
    let word = log.lines().take(20).find_map(|line| line.strip_prefix(PICTURE))?;
    Some(Played { look: super::profiles::look_named(word.trim())?, average: s.average, low: s.low, card })
}

/// The last run's peak memory as last read; `None` where it said none.
pub(super) fn peak() -> Option<Peak> {
    *PEAK.lock().unwrap_or_else(|e| e.into_inner())
}

/// The last `peak memory:` line's figures in a run's output `log`.
pub(super) fn peak_of(log: &str) -> Option<Peak> {
    let number = |s: &str, after: &str| -> Option<u64> {
        let rest = &s[s.find(after)? + after.len()..];
        rest[..rest.find(' ')?].parse().ok()
    };
    log.lines().rev().find_map(|raw| {
        let line = raw.get(raw.find("peak memory: ")?..)?;
        Some(Peak { card_mb: number(line, "the card's own ")?, pc_mb: number(line, "the PC's ")? })
    })
}

/// The last session as last read; `None` where there is none to show.
pub(super) fn last() -> Option<Session> {
    LAST.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Reads the newest Play's output off the window's thread, then paints.
pub(super) fn look(window: HWND) {
    let target = window as usize;
    std::thread::spawn(move || {
        let Ok(home) = super::super::home() else { return };
        let text = newest_play(&home.join("logs"))
            .and_then(|path| Some((String::from_utf8_lossy(&std::fs::read(&path).ok()?).into_owned(), began_of(&path)?)));
        let found = text.as_ref().and_then(|(text, began)| of_log(text, began));
        // (How it went and what held it back, 2026-12-22: `recap`.)
        recap::note(&home, text.as_ref().map(|(text, _)| text.as_str()), found.as_ref());
        *PLAYED.lock().unwrap_or_else(|e| e.into_inner()) =
            text.as_ref().zip(found.as_ref()).and_then(|((text, _), s)| played_of(text, s, recap::card_was_the_limit()));
        *PEAK.lock().unwrap_or_else(|e| e.into_inner()) = text.as_ref().and_then(|(text, _)| peak_of(text));
        *LAST.lock().unwrap_or_else(|e| e.into_inner()) = found;
        // SAFETY: a message to our window (gone: not delivered).
        unsafe { PostMessageW(target as HWND, super::REFRESH, 0, 0) };
    });
}

/// The newest `run-*-play*.txt` in `logs`, by the date and time in its name.
fn newest_play(logs: &Path) -> Option<PathBuf> {
    std::fs::read_dir(logs)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("run-") && n.ends_with(".txt") && n.contains("-play")))
        .max()
}

/// `YYYY-MM-DD HH:MM` from a run's file name (`run-2026-12-18_21-14-05-play.txt`).
fn began_of(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?;
    let stamp = name.strip_prefix("run-")?.get(..16)?;
    let b = stamp.as_bytes();
    (b[4] == b'-' && b[10] == b'_' && b[13] == b'-').then(|| format!("{} {}:{}", &stamp[..10], &stamp[11..13], &stamp[14..16]))
}

/// Fewer draws a frame than this is a menu, a pause or a loading screen, not
/// play: the owner's 2.1 run (2026-12-19) drew 1 to 14 a frame in menus at
/// 450 to 1,000 fps and about 600 loading, against 2,000 to 17,000 in play.
const LEAST_PLAY_DRAWS: f64 = 2_000.0;
/// More frames a second than this is not play either (a title that renders
/// next to nothing while paused).
const MOST_PLAY_FPS: f64 = 300.0;
/// A stats line's usual span, where the stamps cannot say (the first one).
const READING_SECONDS: f64 = 5.0;

/// Whether a stats reading of `fps` and `draws` a frame is of play.
fn is_play(fps: f64, draws: f64) -> bool {
    fps > 0.0 && fps <= MOST_PLAY_FPS && draws >= LEAST_PLAY_DRAWS
}

/// A line's leading stamp in seconds, with its fraction
/// (`2026-12-19T16:12:15.239265Z`).
fn stamp_seconds(line: &str) -> Option<f64> {
    let whole = crate::support::stamp(line)? as f64;
    let fraction = line.get(19..).filter(|r| r.starts_with('.')).map_or(0.0, |r| {
        let digits: String = r[1..].chars().take_while(char::is_ascii_digit).take(6).collect();
        if digits.is_empty() { 0.0 } else { digits.parse::<f64>().unwrap_or(0.0) / 10f64.powi(digits.len() as i32) }
    });
    Some(whole + fraction)
}

/// The engine's line of the frames shown a second with frame generation, right
/// after its stats line (cmac's `host.rs`, 2026-12-21).
fn shown_of(line: &str) -> Option<f64> {
    const SAYS: &str = "shown with frame generation: ";
    line.get(line.find(SAYS)? + SAYS.len()..)?.split(' ').next()?.parse().ok().filter(|v: &f64| v.is_finite() && *v > 0.0)
}

/// The session in a run's output `log`, begun at `began`. Only play counts
/// ([`is_play`]): menus, pauses and loading screens ran at 300 to 1,000 fps
/// and made a card of "122 fps average" from 30 to 50 fps of play (the
/// owner, 2026-12-19). The average is the play's frames over its time, each
/// reading's frames its rate times the time since the reading before; the
/// slowest 5% is of the play's readings alone.
pub(super) fn of_log(log: &str, began: &str) -> Option<Session> {
    let (mut first, mut last) = (None::<i64>, None::<i64>);
    let mut previous = None::<f64>;
    let (mut frames, mut time) = (0.0, 0.0);
    let mut rates = Vec::new();
    // The frames shown, and over how much of the play they were generated; the
    // reading last counted (its drawn frames and span), for the line after it.
    let (mut shown, mut generated, mut counted) = (0.0, 0.0, None::<(f64, f64)>);
    for raw in log.lines() {
        let line = crate::support::plain(raw);
        if let Some(at) = crate::support::stamp(&line) {
            first = first.or(Some(at));
            last = Some(at);
        }
        if let Some([fps, _, draws, ..]) = crate::support::stats(&line) {
            let at = stamp_seconds(&line);
            let span = match (previous, at) {
                (Some(before), Some(now)) if now > before && now - before <= 60.0 => now - before,
                _ => READING_SECONDS,
            };
            previous = at.or(previous);
            counted = is_play(fps, draws).then_some((fps * span, span));
            if is_play(fps, draws) {
                shown += fps * span;
                frames += fps * span;
                time += span;
                rates.push(fps);
            }
        } else if let Some(rate) = shown_of(&line)
            && let Some((drawn, span)) = counted.take()
        {
            shown += rate * span - drawn;
            generated += span;
        }
    }
    if rates.len() < LEAST || time <= 0.0 {
        return None;
    }
    let average = frames / time;
    let low = (rates.len() >= LEAST_LOW).then(|| {
        rates.sort_by(f64::total_cmp);
        rates[(rates.len() - 1) * 5 / 100]
    });
    Some(Session { began: began.to_owned(), seconds: (last? - first?).max(0), average, shown: (generated * 2.0 > time).then_some(shown / time), low })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reading(at: i64, fps: f64) -> String {
        format!(
            "2026-12-18T21:{:02}:{:02}Z  INFO cmac_gpu::host: {fps:.1} fps, 7.0 ms/frame (0.1 preparing), 3000 draws/frame; dropped per frame: 0 without a host pipeline (0 being made)",
            at / 60,
            at % 60
        )
    }

    #[test]
    fn the_card_says_what_the_engine_logged() {
        let mut log = String::from("2026-12-18T21:00:00Z  INFO mudskipper: starting\n");
        for n in 1..=40 {
            log.push_str(&reading(n * 5, if n == 3 || n == 4 { 30.0 } else { 120.0 }));
            log.push('\n');
        }
        let s = of_log(&log, "2026-12-18 21:00").expect("a card");
        assert_eq!(s.seconds, 200);
        assert!((s.average - (38.0 * 120.0 + 60.0) / 40.0).abs() < 1e-9);
        assert_eq!(s.low, Some(30.0), "the slowest 5% of 40 readings");
        // Too short: no card; short: no slowest 5%.
        assert_eq!(of_log(&reading(5, 60.0), "x"), None);
        let short: String = (1..=8).map(|n| reading(n * 5, 60.0) + "\n").collect();
        assert_eq!(of_log(&short, "x").and_then(|s| s.low), None);
        assert_eq!(began_of(Path::new("run-2026-12-18_21-14-05-play-2.txt")).as_deref(), Some("2026-12-18 21:14"));
        assert_eq!(began_of(Path::new("run-1765-play.txt")), None);
    }

    /// A stats line as the owner's 2.1 run has it (2026-12-19), colour codes
    /// and all.
    fn owner_line(at: &str, fps: f64, draws: u32) -> String {
        format!(
            "\u{1b}[2m2026-12-19T16:{at}Z\u{1b}[0m \u{1b}[32m INFO\u{1b}[0m \u{1b}[2mcmac_gpu::host\u{1b}[0m\u{1b}[2m:\u{1b}[0m {fps:.1} fps, {:.1} ms/frame (0.8 ms preparing: copies 0.0 ms 0.0 MB; 0.4 ms on the GPU; 0.0 ms copying back 0.0 MB), {draws} draws/frame; dropped per frame: 0 without a host pipeline (0 being made, 0 left out so far), 0 indirect executions; the card about 97% busy",
            1000.0 / fps
        )
    }

    /// Menus and loading screens are left out, and the average is frames
    /// over time: the owner's card said 122 fps of a run played at 30 to 50.
    #[test]
    fn the_card_counts_play_alone_and_frames_over_time() {
        let mut log = String::new();
        // Menus and loading: hundreds of fps, few draws.
        for (n, (fps, draws)) in [(488.9, 1), (651.3, 11), (1000.0, 14), (964.6, 12), (217.8, 627), (355.6, 454)].into_iter().enumerate() {
            log.push_str(&owner_line(&format!("10:{:02}.000000", n * 5), fps, draws));
            log.push('\n');
        }
        // Play: 30 readings, 5 s apart, then one 10 s after a hitch.
        for n in 0..30 {
            let fps = if n % 3 == 0 { 30.0 } else { 45.0 };
            let at = 630 + n * 5;
            log.push_str(&owner_line(&format!("{}:{:02}.000000", at / 60, at % 60), fps, 7839 + n));
            log.push('\n');
        }
        log.push_str(&owner_line("13:05.000000", 60.0, 2_500));
        log.push('\n');
        let s = of_log(&log, "2026-12-19 16:10").expect("a card");
        // Frames: 10 readings at 30 and 20 at 45 over 5 s each, then 60
        // over 10 s.
        let frames = 5.0 * (10.0 * 30.0 + 20.0 * 45.0) + 10.0 * 60.0;
        assert!((s.average - frames / 160.0).abs() < 1e-6, "{}", s.average);
        assert!(s.average < 50.0, "no menu in it: {}", s.average);
        assert_eq!(s.low, Some(30.0));
        assert_eq!(s.shown, None, "no frame generation");
        // With it: each reading's shown frames, menus' never counted.
        let mut with = owner_line("10:00.000000", 900.0, 12) + "\n2026-12-19T16:10:00.1Z  INFO cmac_gpu::host: shown with frame generation: 1800.0 a second (2 for each of the title's)\n";
        for n in 0..30 {
            with.push_str(&owner_line(&format!("{}:{:02}.000000", 11 + n * 5 / 60, (n * 5) % 60), 50.0, 5_000));
            with.push('\n');
            // (Off for five of the readings: those count as drawn.)
            if n >= 5 {
                with.push_str("2026-12-19T16:11:00.1Z  INFO cmac_gpu::host: shown with frame generation: 100.0 a second (2 for each of the title's)\n");
            }
        }
        let s = of_log(&with, "x").expect("a card");
        assert!((s.average - 50.0).abs() < 1e-9);
        let shown = s.shown.expect("generated for most of it");
        assert!(shown > 80.0 && shown < 95.0, "{shown}");
        // Menus alone: no card.
        let menus: String = (0..20).map(|n| owner_line(&format!("{}:{:02}.0", 20 + n * 5 / 60, (n * 5) % 60), 900.0, 12) + "\n").collect();
        assert_eq!(of_log(&menus, "x"), None);
        assert!(is_play(51.0, 7839.0) && !is_play(217.8, 627.0) && !is_play(350.0, 5000.0) && !is_play(0.0, 5000.0));
        assert_eq!(stamp_seconds("2026-12-19T16:12:15.25Z x").map(|s| s.fract()), Some(0.25));
    }

    /// What a play offers (2026-12-23): a faster choice only where the card held it under 40, a
    /// better one only with room to spare, never past either end, and nothing where another
    /// choice, or settings of one's own, were played.
    #[test]
    fn a_play_offers_a_step_faster_or_better() {
        let played = |look, average, low, card| Played { look, average, low, card };
        for look in 0..3 {
            let slow = played(look, 27.0, Some(18.0), true);
            assert_eq!(slow.offer(look), look.checked_sub(1), "{look}");
            assert_eq!(played(look, 27.0, Some(18.0), false).offer(look), None, "not the card: less picture would not help");
            assert_eq!(played(look, 50.2, Some(29.5), true).offer(look), None, "good enough");
            assert_eq!(played(look, 90.0, Some(60.0), false).offer(look), (look < 2).then_some(look + 1), "{look}");
            assert_eq!(played(look, 90.0, Some(35.0), false).offer(look), None, "it drops too far");
            assert_eq!(played(look, 90.0, None, false).offer(look), None, "too short to say");
            assert_eq!(slow.offer((look + 1) % 3), None, "played with another one");
        }
        let s = Session { began: "x".into(), seconds: 900, average: 27.0, shown: None, low: Some(18.0) };
        let log = |word: &str| format!("Detected: a card\nengine         CMAC\n{PICTURE}{word}\ncmac switch    A=1\n");
        assert_eq!(played_of(&log("balanced"), &s, true), Some(played(1, 27.0, Some(18.0), true)));
        assert_eq!(played_of(&log("cmac"), &s, false).map(|p| p.look), Some(2));
        assert_eq!((played_of(&log("own"), &s, true), played_of("Detected: a card\n", &s, true)), (None, None));
    }

    #[test]
    fn the_badge_takes_the_last_peak_line() {
        let log = "2026-12-19T20:00:05Z  INFO cmac_gpu::peakmem: peak memory: the card's own 6100 MB, the PC's 4000 MB (the most in use so far)
2026-12-19T20:01:05Z  INFO mudskipper_gpu::peakmem: peak memory: the card's own 9800 MB, the PC's 6150 MB (the most in use so far)
2026-12-19T20:02:00Z  INFO cmac_gpu::host: 60.0 fps";
        assert_eq!(peak_of(log), Some(Peak { card_mb: 9800, pc_mb: 6150 }));
        assert_eq!(peak_of("no such line"), None);
        assert_eq!(peak_of("peak memory: the card's own lots"), None);
    }
}
