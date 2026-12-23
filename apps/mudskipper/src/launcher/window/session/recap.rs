//! What the last session's card says under its figures (2026-12-22, the
//! owner: the launcher is to say how the last session went and what held it
//! back, in plain words): how many hitches the play had, the one thing that
//! limited the frame rate where the run's output can say, and a bad end.
//! Read from the same play log as the card's figures, by the same reading of
//! what is play ([`super::is_play`]); nothing is asked of the engine and
//! nothing is sent anywhere.
//!
//! What is read, all of it the NVIDIA engine's (the other engine says none of
//! these lines, and then nothing is said here):
//! - the frame-rate line's end, "the card about N% busy" (cmac-gpu `host.rs`,
//!   `busy_text`): the card busy for 95% of a reading or more limited that
//!   reading, the engine's own rule for a second (`overlay/record.rs`,
//!   `bound`);
//! - "hitch: frame interval exceeded threshold" (`host.rs`, `hitch_line`): a
//!   frame of 65 ms or more, counted where the reading after it is of play.
//!   Not counted at all where `CMAC_HITCH_MS` was given: the threshold is
//!   then another, or the line is off;
//! - "card memory, the system's count: the card's own in use A MB of a budget
//!   of B MB" (`host.rs`, `card_memory_line`), after a reading of play: kept
//!   in the history, and no limit is named for a run that went past B;
//! - "title: ending (" (cmac-hle `lifecycle.rs`): the run closed as a player
//!   closes it; and, after the last frame-rate line, what a run that froze or
//!   crashed says ([`bad_end`]). A log that says neither (cut off, or the game
//!   still runs) says nothing of its end.
//!
//! Right before clever. A limit is named only where two minutes of play or
//! more say so six readings in ten, and only the graphics card: an idle card
//! alone does not prove the processor (cmac-gpu `overlay/alerts.rs`), and the
//! play log has no line of the submitting thread's time. No limit is named
//! for a run that went past its memory budget: which of the two it was, the
//! log does not say. No advice is given: what helps a card at its limit
//! lowers the picture, and the other causes (other programs holding the
//! card's memory, shaders not prepared) need a run that shows them, which
//! none of the logs this was written from does.
//!
//! Each session read is also kept as one line of numbers in `sessions.txt`
//! beside the launcher's settings ([`keep`]): when it began, then figures and
//! fixed words alone, no name and no path. The newest [`MOST`] stay, about
//! 100 bytes each, so the file stays under 4 KB. It is not among the files
//! the bug report zips (`crate::ziplogs`).

use std::path::Path;
use std::sync::Mutex;

use mudskipper_core::i18n::{format as tf, text as t};

/// The card busy for this share of a reading or more: the card limited it.
const CARD_BOUND: f64 = 95.0;
/// "Most of the time": this many readings in a hundred.
const MOST_OF_THE_TIME: u64 = 60;
/// The frame-rate line of the NVIDIA engine: the only one whose hitches,
/// busy share and card memory this reads.
const NVIDIA: &str = "cmac_gpu::host:";
/// The engine's line of a frame at or over its hitch threshold.
const HITCH: &str = "hitch: frame interval exceeded threshold";
/// The hitch threshold given by hand (the launcher's header and the
/// engine's `launch` line name every switch set, as `NAME=value`).
const THRESHOLD_SET: &str = "CMAC_HITCH_MS=";
/// The card memory line, right after a frame-rate line.
const MEMORY: &str = "card memory, the system's count: ";
/// The title ends as a player closing it ends it.
const ENDING: &str = "title: ending (";

/// How a run ended, as its output says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum End {
    /// Closed by the player.
    Closed,
    /// It froze or crashed, and drew nothing after.
    Failed,
    /// The output does not say (cut off, or the game still runs).
    Unknown,
}

/// How a session went, beyond the card's figures.
#[derive(Clone, Debug, PartialEq)]
struct Recap {
    /// The readings of play ([`super::is_play`]).
    readings: u32,
    /// The hitches in play; `None` where the output cannot say.
    hitches: Option<u32>,
    /// The play readings that say how busy the card was, and those of them
    /// the card limited ([`CARD_BOUND`]).
    busy_known: u32,
    card: u32,
    /// The most of its video memory budget the game used in play, in percent,
    /// and whether it was ever past it.
    memory: Option<(u32, bool)>,
    ended: End,
}

impl Recap {
    /// Whether the graphics card limited the play most of the time: two
    /// minutes of play or more, [`MOST_OF_THE_TIME`] of all its readings
    /// (one that does not say counts against), and the game never past its
    /// memory budget.
    fn card_limited(&self) -> bool {
        let over = self.memory.is_some_and(|(_, over)| over);
        self.readings as usize >= super::LEAST_LOW && !over && u64::from(self.card) * 100 >= u64::from(self.readings) * MOST_OF_THE_TIME
    }
}

static LAST: Mutex<Option<Recap>> = Mutex::new(None);

/// What the last session's card says under its figures, in the display
/// language: at most three lines, none where there is nothing to say. Safe
/// in `draw`: nothing here takes the window.
pub(in super::super) fn lines() -> Vec<String> {
    LAST.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(told).unwrap_or_default()
}

/// Whether the graphics card limited the last session most of the time
/// ([`Recap::card_limited`]).
pub(super) fn card_was_the_limit() -> bool {
    LAST.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(Recap::card_limited)
}

/// [`lines`] for `r`: its hitches, then the limit, then a bad end.
fn told(r: &Recap) -> Vec<String> {
    let mut lines = Vec::new();
    if let Some(hitches) = r.hitches {
        lines.push(tf("launcher.home.session.hitches", &[&hitches]));
    }
    if r.card_limited() {
        lines.push(t("launcher.home.session.limit_card").to_owned());
    }
    if r.ended == End::Failed {
        lines.push(t("launcher.home.session.ended_badly").to_owned());
    }
    lines
}

/// Takes the newest Play's output as [`super::look`] read it, with the card's
/// figures of it: what [`lines`] says from now on, and the session's line in
/// the history under `home`. Nothing where there is no card to say it on.
/// Called off the window's thread.
pub(super) fn note(home: &Path, log: Option<&str>, session: Option<&super::Session>) {
    let recap = taken(home, log, session);
    *LAST.lock().unwrap_or_else(|e| e.into_inner()) = recap;
}

/// What [`note`] takes of a run's output: how its session went, its line kept
/// in the history under `home`.
fn taken(home: &Path, log: Option<&str>, session: Option<&super::Session>) -> Option<Recap> {
    let (log, session) = log.zip(session)?;
    let recap = of_log(log)?;
    keep(home, &entry(session, &recap));
    Some(recap)
}

/// What stands in `line` between `before` and the first `after` behind it.
fn between<'a>(line: &'a str, before: &str, after: &str) -> Option<&'a str> {
    let rest = &line[line.find(before)? + before.len()..];
    Some(&rest[..rest.find(after)?])
}

/// A frame-rate line's "the card about N% busy"; none where the engine had
/// no card clock, or the line is cut off before it.
fn busy_of(line: &str) -> Option<f64> {
    between(line, "the card about ", "% busy")?.parse().ok().filter(|busy: &f64| busy.is_finite())
}

/// The card memory line's megabytes in use and of budget; none of a line cut
/// off inside them.
fn memory_of(line: &str) -> Option<(u64, u64)> {
    let line = &line[line.find(MEMORY)?..];
    let used = between(line, "the card's own in use ", " MB of a budget of ")?.parse().ok()?;
    let budget = between(line, " MB of a budget of ", " MB")?.parse().ok()?;
    Some((used, budget))
}

/// Whether `line` is one a run that froze or crashed says: the hang watch's
/// (no frame for 20 s, each engine's loader, `minidump.rs`), an unhandled
/// exception's (cmac-loader `crash.rs`), a panic's, or the title saving its
/// own crash report. Not the stall watch's "no frame begun for N s (frame
/// M)": a long load says that too.
fn bad_end(line: &str) -> bool {
    (line.contains("no frame begun for ") && line.contains("(still frame "))
        || line.contains("unhandled exception 0x")
        || line.contains("panicked at")
        || line.contains(" title: WER - ")
}

/// How the session in a run's output `log` went; none under half a minute of
/// play ([`super::LEAST`]), where there is no card either.
fn of_log(log: &str) -> Option<Recap> {
    let mut r = Recap { readings: 0, hitches: Some(0), busy_known: 0, card: 0, memory: None, ended: End::Unknown };
    // Since the last frame-rate line: the hitches said, whether that line was
    // of play, and whether a bad end was said.
    let (mut pending, mut play, mut bad) = (0u32, false, false);
    let mut nvidia = false;
    for raw in log.lines() {
        let line = crate::support::plain(raw);
        if let Some([fps, _, draws, ..]) = crate::support::stats(&line) {
            play = super::is_play(fps, draws);
            // (The game drew again: whatever was said before was not its end.)
            bad = false;
            nvidia |= line.contains(NVIDIA);
            if play {
                r.readings += 1;
                r.hitches = r.hitches.map(|n| n + pending);
                if let Some(busy) = busy_of(&line) {
                    r.busy_known += 1;
                    r.card += u32::from(busy >= CARD_BOUND);
                }
            }
            pending = 0;
        } else if line.contains(HITCH) {
            pending += 1;
        } else if let Some((used, budget)) = memory_of(&line) {
            if play && budget > 0 {
                let share = (used.saturating_mul(100).saturating_add(budget / 2) / budget).min(999) as u32;
                let (most, over) = r.memory.unwrap_or((0, false));
                r.memory = Some((most.max(share), over || used > budget));
            }
        } else if line.contains(ENDING) {
            r.ended = End::Closed;
        } else if bad_end(&line) {
            bad = true;
        } else if line.contains(THRESHOLD_SET) {
            r.hitches = None;
        }
    }
    if (r.readings as usize) < super::LEAST {
        return None;
    }
    if !nvidia {
        r.hitches = None;
    }
    if bad && r.ended != End::Closed {
        r.ended = End::Failed;
    }
    Some(r)
}

/// The history's file beside the launcher's settings, its first line, and
/// the most sessions it keeps (older ones are dropped).
const FILE: &str = "sessions.txt";
const HEAD: &str = "Mudskipper sessions 1";
const MOST: usize = 30;
/// A history line's first characters: when its run began, `YYYY-MM-DD HH:MM`.
const BEGAN: usize = 16;

/// When the run of a history line began; none of a line that is not one.
fn began(line: &str) -> Option<&str> {
    let stamp = line.get(..BEGAN)?;
    let b = stamp.as_bytes();
    (b[4] == b'-' && b[7] == b'-' && b[10] == b' ' && b[13] == b':').then_some(stamp)
}

/// A session's line for the history: when it began, then figures and fixed
/// words alone. What the output did not say is left out.
fn entry(s: &super::Session, r: &Recap) -> String {
    let mut line = format!("{} seconds={} readings={} fps={:.1}", s.began, s.seconds, r.readings, s.average);
    if let Some(shown) = s.shown {
        line.push_str(&format!(" shown={shown:.1}"));
    }
    if let Some(low) = s.low {
        line.push_str(&format!(" low={low:.1}"));
    }
    if let Some(hitches) = r.hitches {
        line.push_str(&format!(" hitches={hitches}"));
    }
    if r.busy_known > 0 {
        line.push_str(&format!(" card={}", u64::from(r.card) * 100 / u64::from(r.readings.max(1))));
    }
    if let Some((share, _)) = r.memory {
        line.push_str(&format!(" memory={share}"));
    }
    line.push_str(match r.ended {
        End::Closed => " ended=closed",
        End::Failed => " ended=failed",
        End::Unknown => " ended=unknown",
    });
    line
}

/// The history `old` with `entry` in it: in the place of the same run's line
/// (read again, or read while it still ran), the runs in the order they
/// began, the newest [`MOST`] kept. Lines that are no session's are dropped.
fn with(old: &str, entry: &str) -> String {
    let mut lines: Vec<&str> = old.lines().filter(|l| began(l).is_some() && began(l) != began(entry)).collect();
    lines.push(entry);
    lines.sort_by(|a, b| began(a).cmp(&began(b)));
    let mut out = String::from(HEAD);
    out.push('\n');
    for line in &lines[lines.len().saturating_sub(MOST)..] {
        out.push_str(line);
        out.push('\n');
    }
    out
}

/// Keeps `entry` in the history under `home`; written only where it changes.
fn keep(home: &Path, entry: &str) {
    let path = home.join(FILE);
    let old = std::fs::read_to_string(&path).unwrap_or_default();
    let new = with(&old, entry);
    if new != old {
        let _ = std::fs::write(&path, new);
    }
}

#[cfg(test)]
mod tests {
    use super::super::Session;
    use super::*;

    // Real play logs of the owner's RTX card (2026-12-20 and 21), cut down by
    // a script to the kinds of line this file reads and their look-alikes
    // (the stall watch's), in order, each line as it was written, colour
    // codes and all; only a Windows path reads `<path>`. What the tests
    // expect of them was counted by a second reading of the same files (a
    // script of its own, not this code).

    /// Closed by the player after two and a half minutes in the world, the
    /// card at its limit in 27 readings of 30. Six hitch lines, four of them
    /// before readings of the menu or of loading.
    const CLOSED: &str = include_str!("play-2026-12-21_23-12.txt");
    /// It froze: the hang watch spoke after its last reading. The card at
    /// its limit in 19 readings of 27; 8 of its 15 hitch lines in play.
    const FROZE: &str = include_str!("play-2026-12-21_21-42.txt");
    /// Under a minute in the world after a long while in the menu.
    const SHORT: &str = include_str!("play-2026-12-21_22-50.txt");
    /// Three minutes with the card 64% to 94% busy, never at its limit.
    const STEADY: &str = include_str!("play-2026-12-21_01-47.txt");
    /// The end alone of a run that crashed: its last eight readings, then
    /// all it said (the hang watch, two unhandled exceptions, the title's
    /// own crash report).
    const CRASHED: &str = include_str!("play-2026-12-20_20-37-end.txt");

    const CARD: &str = "The graphics card was the limit most of the time.";
    const BADLY: &str = "It ended with a freeze or a crash.";

    /// `log` up to the end of the line of its `n`th reading of play.
    fn first(log: &str, n: usize) -> &str {
        let (mut end, mut seen) = (0, 0);
        for line in log.split_inclusive('\n') {
            end += line.len();
            if let Some([fps, _, draws, ..]) = crate::support::stats(&crate::support::plain(line))
                && super::super::is_play(fps, draws)
            {
                seen += 1;
                if seen == n {
                    break;
                }
            }
        }
        &log[..end]
    }

    #[test]
    fn a_session_closed_by_the_player_says_its_hitches_and_its_limit() {
        let r = of_log(CLOSED).expect("a card");
        assert_eq!(r, Recap { readings: 30, hitches: Some(2), busy_known: 30, card: 27, memory: Some((58, false)), ended: End::Closed });
        assert_eq!(told(&r), ["Hitches: 2", CARD]);
    }

    #[test]
    fn a_session_that_froze_says_so_after_its_hitches_and_its_limit() {
        let r = of_log(FROZE).expect("a card");
        assert_eq!(r, Recap { readings: 27, hitches: Some(8), busy_known: 27, card: 19, memory: Some((57, false)), ended: End::Failed });
        assert_eq!(told(&r), ["Hitches: 8", CARD, BADLY]);
        // Cut off before the hang watch spoke: nothing of its end.
        let r = of_log(&FROZE[..FROZE.find("(still frame").expect("the hang watch's line")]).expect("a card");
        assert_eq!(r, Recap { ended: End::Unknown, ..of_log(FROZE).expect("a card") });
        assert_eq!(told(&r), ["Hitches: 8", CARD]);
    }

    #[test]
    fn a_session_that_crashed_says_so() {
        let r = of_log(CRASHED).expect("a card");
        // (The card at its limit in all eight readings: too few to name it.)
        assert_eq!(r, Recap { readings: 8, hitches: Some(0), busy_known: 8, card: 8, memory: Some((69, false)), ended: End::Failed });
        assert_eq!(told(&r), ["Hitches: 0", BADLY]);
        // Each of what it said is enough alone; the stall watch's lines are
        // not: a long load has those too.
        let with_only = |what: &str| -> String { CRASHED.lines().filter(|l| l.contains("cmac_gpu::host") || l.contains(what)).map(|l| format!("{l}\n")).collect() };
        for what in ["WER - ", "unhandled exception", "(still frame"] {
            assert_eq!(of_log(&with_only(what)).map(|r| r.ended), Some(End::Failed), "{what}");
        }
        assert_eq!(of_log(&with_only("cmac_gpu::stall")).map(|r| r.ended), Some(End::Unknown));
        let bad = |log: &str| log.lines().filter(|l| bad_end(&crate::support::plain(l))).count();
        assert_eq!((bad(CRASHED), bad(FROZE)), (6, 2));
        // No line of three sessions that ended well is taken for a bad end.
        assert_eq!((bad(CLOSED), bad(SHORT), bad(STEADY)), (0, 0, 0));
        // (No log here has a panic: the line as Rust writes it.)
        assert!(bad_end("thread 'cmac-list-0' panicked at crates/cmac-gpu/src/host.rs:1:1:"));
    }

    #[test]
    fn under_two_minutes_of_play_no_limit_is_named() {
        let r = of_log(SHORT).expect("a card");
        // (The card at its limit in nine readings of ten; three hitch lines,
        // all at the menu or while loading.)
        assert_eq!(r, Recap { readings: 10, hitches: Some(0), busy_known: 10, card: 9, memory: Some((53, false)), ended: End::Closed });
        assert_eq!(told(&r), ["Hitches: 0"]);
        // The run that froze, read a reading short of its first two minutes
        // of play (the card in 15 of 23), then with it (16 of 24).
        let r = of_log(first(FROZE, 23)).expect("a card");
        assert_eq!((r.readings, r.card), (23, 15));
        assert_eq!(told(&r), ["Hitches: 8"]);
        let r = of_log(first(FROZE, 24)).expect("a card");
        assert_eq!((r.readings, r.card), (24, 16));
        assert_eq!(told(&r), ["Hitches: 8", CARD]);
        // Under half a minute: no card on Home, and nothing here.
        assert_eq!(of_log(first(CLOSED, 5)), None);
        assert_eq!(of_log(first(CLOSED, 6)).map(|r| told(&r)), Some(vec!["Hitches: 2".to_owned()]));
    }

    #[test]
    fn a_card_under_its_limit_is_not_named() {
        let r = of_log(STEADY).expect("a card");
        assert_eq!(r, Recap { readings: 35, hitches: Some(6), busy_known: 35, card: 0, memory: Some((63, false)), ended: End::Closed });
        assert_eq!(told(&r), ["Hitches: 6"]);
        // Six readings in ten. The counts of four more of the owner's runs
        // (readings of play, those with the card at its limit), then the edge.
        let limited = |readings, card| Recap { readings, card, busy_known: readings, ..r.clone() }.card_limited();
        assert!(!limited(116, 62) && !limited(299, 170) && limited(29, 18) && limited(86, 60));
        assert!(limited(25, 15) && !limited(25, 14));
    }

    /// (No log of the owner's went past its budget, 82% at the most: the
    /// budget in a real one is made smaller here.)
    #[test]
    fn past_its_memory_budget_no_limit_is_named() {
        let tight = CLOSED.replace(" MB of a budget of 15227 MB", " MB of a budget of 8192 MB");
        assert_ne!(tight, CLOSED);
        let r = of_log(&tight).expect("a card");
        assert_eq!(r, Recap { memory: Some((108, true)), ..of_log(CLOSED).expect("a card") });
        assert_eq!(told(&r), ["Hitches: 2"]);
    }

    #[test]
    fn hitches_are_not_counted_where_the_output_cannot_say() {
        // A threshold of one's own: the launcher's header names each switch
        // of a run so (no log of the owner's has this one).
        let traced = format!("cmac switch    CMAC_HITCH_MS=35 (NVIDIA benchmark trial)\n{CLOSED}");
        let r = of_log(&traced).expect("a card");
        assert_eq!(r, Recap { hitches: None, ..of_log(CLOSED).expect("a card") });
        assert_eq!(told(&r), [CARD]);
        // The other engine says no hitch line and not how busy the card was.
        // (Its frame-rate line as its `host.rs` writes it: no play log of it
        // on the owner's PC has a reading.)
        let other = "2026-12-20T22:50:00.000000Z  INFO mudskipper_gpu::host: 48.0 fps, 20.8 ms/frame (1.2 preparing: copies 0.1 ms 0.2 MB, textures 0.0 ms 0.0 MB; 9.0 on the GPU; 0.0 copying back 0.0 MB), 6500 draws/frame, dropped 0 without a host pipeline (0 being made, 0 left out so far) and 0 indirect; heap buffers 1.0 passes 0.1 ms\n".repeat(30);
        let r = of_log(&other).expect("a card");
        assert_eq!(r, Recap { readings: 30, hitches: None, busy_known: 0, card: 0, memory: None, ended: End::Unknown });
        assert!(told(&r).is_empty());
    }

    /// The launcher reads a log the game may still write.
    #[test]
    fn a_log_cut_off_says_less_and_never_guesses_its_end() {
        assert!(CLOSED.is_ascii() && CRASHED.is_ascii(), "cut anywhere");
        // Before the title's ending lines: all but how it ended.
        let r = of_log(&CLOSED[..CLOSED.find("title: constraining").expect("its end")]).expect("a card");
        assert_eq!(r, Recap { ended: End::Unknown, ..of_log(CLOSED).expect("a card") });
        assert_eq!(told(&r), ["Hitches: 2", CARD]);
        // Inside its last reading's line, before how busy the card was: the
        // reading counts, and against the card.
        let r = of_log(&CLOSED[..CLOSED.rfind("the card about").expect("a reading")]).expect("a card");
        assert_eq!((r.readings, r.busy_known, r.card, r.ended), (30, 29, 26, End::Unknown));
        // At its half, two readings of play in: no card, so nothing.
        assert_eq!(of_log(&CLOSED[..CLOSED.len() / 2]), None);
        // The crashed run's end, cut at every byte from its last card memory
        // line on: a bad end from the hang watch's line on, and nothing else
        // changes.
        let said = CRASHED.find("(still frame ").expect("the hang watch's line") + "(still frame ".len();
        for end in CRASHED.rfind("card memory").expect("a reading")..=CRASHED.len() {
            let ended = if end < said { End::Unknown } else { End::Failed };
            let whole = Recap { readings: 8, hitches: Some(0), busy_known: 8, card: 8, memory: Some((69, false)), ended };
            assert_eq!(of_log(&CRASHED[..end]), Some(whole), "cut at {end}");
        }
    }

    #[test]
    fn the_history_keeps_each_run_once_in_order_and_the_newest_thirty() {
        let (earlier, later) = ("2026-12-21 21:42 seconds=281 ended=failed", "2026-12-21 23:12 seconds=300 ended=closed");
        assert_eq!(with("", later), format!("{HEAD}\n{later}\n"));
        // An earlier run read later stands before; a run read again stands
        // once, as last read.
        let both = with(&with("", later), earlier);
        assert_eq!(both, format!("{HEAD}\n{earlier}\n{later}\n"));
        let again = "2026-12-21 23:12 seconds=300 ended=unknown";
        assert_eq!(with(&both, again), format!("{HEAD}\n{earlier}\n{again}\n"));
        assert_eq!(with(&both, later), both, "the same again: nothing to write");
        // What is no session's line is dropped: another head, an empty line, a note.
        assert_eq!(with(&format!("Mudskipper sessions 0\n\nnot a session\n{earlier}\n"), later), both);
        // The newest thirty stay.
        let mut all = String::new();
        for n in 0..40 {
            all = with(&all, &format!("2026-11-{:02} 20:{:02} seconds=60 ended=closed", 1 + n / 2, n % 2));
        }
        let kept: Vec<&str> = all.lines().collect();
        assert_eq!(kept.len(), 1 + MOST);
        assert_eq!((kept[0], kept[1], kept[MOST]), (HEAD, "2026-11-06 20:00 seconds=60 ended=closed", "2026-11-20 20:01 seconds=60 ended=closed"));
    }

    #[test]
    fn a_session_read_is_kept_as_a_line_of_figures() {
        let home = std::env::temp_dir().join(format!("mud-sessions-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let file = home.join(FILE);
        // (The card's figures, by hand.)
        let froze = Session { began: "2026-12-21 21:42".into(), seconds: 281, average: 61.3, shown: Some(119.7), low: Some(44.1) };
        let steady = Session { began: "2026-12-21 01:47".into(), seconds: 399, average: 52.4, shown: None, low: Some(43.1) };
        let (earlier, later) = (
            "2026-12-21 01:47 seconds=399 readings=35 fps=52.4 low=43.1 hitches=6 card=0 memory=63 ended=closed",
            "2026-12-21 21:42 seconds=281 readings=27 fps=61.3 shown=119.7 low=44.1 hitches=8 card=70 memory=57 ended=failed",
        );
        assert_eq!(taken(&home, Some(FROZE), Some(&froze)), of_log(FROZE));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), format!("{HEAD}\n{later}\n"));
        // Read again (the window opened), then an earlier run: each once, in
        // the order they began.
        taken(&home, Some(FROZE), Some(&froze));
        taken(&home, Some(STEADY), Some(&steady));
        let kept = std::fs::read_to_string(&file).unwrap();
        assert_eq!(kept, format!("{HEAD}\n{earlier}\n{later}\n"));
        // Figures and fixed words alone: no name and no path can be in it.
        assert!(kept.chars().all(|c| c.is_ascii_alphanumeric() || " -:=.\n".contains(c)), "{kept}");
        // No card (the game never drew), no log, no figures: nothing taken,
        // nothing kept.
        assert_eq!(taken(&home, Some("2026-12-21T22:22:42Z  INFO mudskipper: starting\n"), Some(&froze)), None);
        assert_eq!(taken(&home, None, Some(&froze)), None);
        assert_eq!(taken(&home, Some(SHORT), None), None);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), kept);
        let _ = std::fs::remove_dir_all(&home);
        // What the output did not say is left out (the other engine's run).
        let other = Recap { readings: 30, hitches: None, busy_known: 0, card: 0, memory: None, ended: End::Unknown };
        let line = entry(&Session { began: "2026-12-20 22:48".into(), seconds: 150, average: 48.0, shown: None, low: None }, &other);
        assert_eq!(line, "2026-12-20 22:48 seconds=150 readings=30 fps=48.0 ended=unknown");
        // A day of play at the most of every figure: thirty still under 4 KB.
        let most = Recap { readings: 17_280, hitches: Some(99_999), busy_known: 17_280, card: 17_280, memory: Some((999, true)), ended: End::Unknown };
        let long = entry(&Session { began: "2026-12-21 21:42".into(), seconds: 86_400, average: 299.9, shown: Some(599.9), low: Some(299.9) }, &most);
        assert!(HEAD.len() + 1 + MOST * (long.len() + 1) < 4096, "{long}");
    }
}
