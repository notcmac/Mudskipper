//! "Copy diagnostics": one text that says what a helper asks first (the
//! version, the PC, the choices, the last failure with the choices it had,
//! the console's last lines), and the last failure kept over a restart of the
//! launcher (2026-12-22).
//!
//! The behaviour is vodka's (skuza-oss/vodka, v0.9.0, commit 10461bb,
//! GPL-3.0-or-later, `launcher/src-tauri/src/diagnostics.rs`), written anew
//! here. Otherwise than vodka's, the last failure is in a file
//! ([`FILE`]), so that it is still there when the launcher was closed
//! after the crash; and the choices are the ones of this launcher's files.
//!
//! Nothing is sent anywhere: [`report`] gives a text, the player pastes it.
//! What it says of the choices are the names and values the launcher itself
//! offers, never a folder or free text; everything else goes through
//! [`super::redact`].

use std::collections::BTreeMap;
use std::time::Duration;

use mudskipper_core::i18n;

use super::choices::{self, Choices};
use super::{Job, console, crash, doctor, redact, settings_file};

/// The last failure, in the launcher's folder.
const FILE: &str = "last-failure.txt";
/// How many of the last lines a report gives, and how long each may be.
const LINES: usize = 100;
const LONGEST: usize = 600;
/// The most a report has, about what a chat takes as one file.
const MOST: usize = 48 << 10;
/// Its parts' heads in [`FILE`].
const CHOICES: &str = "[choices]";
const LAST: &str = "[last lines]";

/// The choices `c` as names and values: the launcher's own, no folders and
/// no free text (`(set)` stands for one).
fn values(c: &Choices) -> BTreeMap<String, String> {
    let plain = |value: &str| value.len() <= 40 && value.chars().all(|ch| ch.is_ascii_alphanumeric() || " ._-+%,x".contains(ch));
    let shown = |value: &str| if plain(value) { value.to_owned() } else { "(set)".to_owned() };
    let mut all = choices::lines(&c.own());
    all.extend(choices::lines(&c.menu("")));
    for of_a_place in ["exe", "import_from"] {
        all.remove(of_a_place);
    }
    let extra = all.remove("extra").unwrap_or_default();
    let mut out: BTreeMap<String, String> = all.iter().filter(|(_, v)| !v.is_empty()).map(|(k, v)| (k.clone(), shown(v))).collect();
    for (name, value) in extra.split(';').filter_map(|pair| pair.split_once('=')) {
        // (Only what is a setting's name; the rest is free text.)
        let name = name.trim();
        if !name.is_empty() && name.len() <= 60 && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.".contains(&b)) {
            out.insert(name.to_owned(), shown(value.trim()));
        }
    }
    out
}

/// `then` against `now`: only what is otherwise.
fn compared(then: &BTreeMap<String, String>, now: &BTreeMap<String, String>) -> String {
    let mut out: Vec<String> = then.iter().filter(|(k, v)| now.get(*k) != Some(v)).map(|(k, v)| format!("{k}={v}")).collect();
    out.extend(now.keys().filter(|k| !then.contains_key(*k)).map(|k| format!("{k} not set")));
    if out.is_empty() { "the same as now".to_owned() } else { format!("as now, but {}", out.join(", ")) }
}

fn time(took: Duration) -> String {
    match took.as_secs() {
        s @ 0..60 => format!("{s} s"),
        s @ 60..3600 => format!("{} min", s / 60),
        s => format!("{} h {:02} min", s / 3600, s / 60 % 60),
    }
}

/// The last lines of `text`, [`LINES`] at most, none longer than [`LONGEST`].
fn last_lines(text: &str) -> Vec<String> {
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(LINES)..]
        .iter()
        .map(|line| {
            let line = crate::support::plain(line);
            let end = line.char_indices().nth(LONGEST);
            match end {
                Some((at, _)) => format!("{}...", &line[..at]),
                None => line,
            }
        })
        .collect()
}

/// What ended a job, where it is a failure: neither its good end nor the
/// player's own Stop.
fn failure(how: &anyhow::Result<u32>) -> Option<String> {
    match how {
        Ok(0 | super::CANCELLED_CODE) => None,
        Ok(code) => Some(format!("ended with exit code {code:#010X}")),
        Err(why) => Some(format!("was not started: {why:#}")),
    }
}

/// The likely cause in English, as the box after a crash finds it
/// (`window::explain_failure`).
fn cause(code: u32, text: &str) -> Option<String> {
    let found = doctor::explain(text, Some(code));
    if found.as_ref().is_none_or(|f| crash::general(f.key))
        && let Some(cause) = crash::cause_of(code, text, choices::Maker::of_this_pc())
    {
        return Some(i18n::english(cause.issue).unwrap_or(cause.issue).to_owned());
    }
    found.map(|f| f.issue)
}

/// The failure as [`FILE`] holds it.
fn written(job: &str, how: &str, took: Duration, at: &str, cause: Option<&str>, c: &Choices, output: &str) -> String {
    let mut out = format!("{job} {how} after {}, on {at} (Mudskipper {})\n", time(took), env!("CARGO_PKG_VERSION"));
    if let Some(cause) = cause {
        out.push_str(&format!("Most likely: {cause}\n"));
    }
    out.push_str(CHOICES);
    out.push('\n');
    for (key, value) in values(c) {
        out.push_str(&format!("{key}={value}\n"));
    }
    out.push_str(LAST);
    out.push('\n');
    for line in last_lines(output) {
        out.push_str(&line);
        out.push('\n');
    }
    out
}

/// A job is over: keeps it where it failed. (Called by the job's own thread,
/// after its end.)
pub(super) fn ended(job: Job, how: &anyhow::Result<u32>, took: Duration, c: &Choices) {
    let Some(what) = failure(how) else { return };
    let Ok(home) = super::home() else { return };
    let output = doctor::tail(&super::latest_output(&home.join("logs")), 256 << 10);
    let crash_log = crash::recent_crash_tail(&home, std::time::SystemTime::now()).unwrap_or_default();
    let cause = how.as_ref().ok().and_then(|&code| cause(code, &format!("{output}\n{crash_log}")));
    let at = super::local_stamp(std::time::SystemTime::now());
    let text = written(job.name(), &what, took, &at, cause.as_deref(), c, &output);
    if let Err(e) = settings_file::write(&home.join(FILE), &redact::this_pc().text(&text)) {
        tracing::warn!("the last failure not kept: {e}");
    }
}

/// The kept failure `kept` as a report tells it: its choices only where they
/// are not the ones of now.
fn told(kept: &str, now: &BTreeMap<String, String>) -> String {
    let (head, rest) = kept.split_once(&format!("{CHOICES}\n")).unwrap_or((kept, ""));
    let (then, lines) = rest.split_once(&format!("{LAST}\n")).unwrap_or((rest, ""));
    format!("{}\nIts choices: {}\nIts last lines:\n{lines}", head.trim_end(), compared(&choices::lines(then), now))
}

/// What a report is made of (apart, so that a test can give its own).
struct Parts {
    engine: String,
    windows: String,
    pc: String,
    /// The PC checks that did not come out well: name and what was found.
    checks: Vec<(String, String)>,
    /// None where no failure is kept.
    failure: Option<String>,
    console: String,
    /// The newest output, for when the console has little.
    output: String,
}

/// The text "Copy diagnostics" gives, for the choices `c` as they are now.
/// It reads files and asks Windows: not for the window's own thread.
///
/// (Its buttons are the window's: the Console page's and the crash box's,
/// `window::copy_report`.)
pub(super) fn report(c: &Choices) -> String {
    let home = super::home().ok();
    let checks = super::pcchecks::report();
    let engine = if super::cmac::chosen(c) {
        super::cmac::find(&super::here()).map_or_else(|why| format!("CMAC, not found: {why}"), |engine| engine.describe())
    } else {
        "Mudskipper".to_owned()
    };
    let parts = Parts {
        engine,
        windows: windows(),
        pc: super::window::found().line.clone(),
        checks: checks.checks.iter().filter(|check| check.level >= super::pcchecks::Level::Recommended).map(|check| (check.name.clone(), check.found.clone())).collect(),
        failure: home.as_ref().map(|h| settings_file::read(&h.join(FILE)).text).filter(|text| !text.is_empty()),
        console: console::text(),
        output: home.map(|h| doctor::tail(&super::latest_output(&h.join("logs")), 128 << 10)).unwrap_or_default(),
    };
    redact::this_pc().text(&composed(c, &parts))
}

fn composed(c: &Choices, parts: &Parts) -> String {
    let now = values(c);
    let mut out = format!(
        "Mudskipper diagnostics\nVersion: {}\nEngine: {}\nWindows: {}\nPC: {}\n",
        env!("CARGO_PKG_VERSION"),
        parts.engine,
        parts.windows,
        parts.pc
    );
    for (name, found) in &parts.checks {
        out.push_str(&format!("Check: {name}: {found}\n"));
    }
    let listed: Vec<String> = now.iter().map(|(k, v)| format!("{k}={v}")).collect();
    out.push_str(&format!("Choices: {}\n", listed.join(", ")));
    match &parts.failure {
        Some(kept) => out.push_str(&format!("\nLast failure: {}", told(kept, &now))),
        None => out.push_str("\nLast failure: none kept\n"),
    }
    out.push_str("\nConsole, its last lines:\n");
    for line in last_lines(&parts.console) {
        out.push_str(&format!("{line}\n"));
    }
    if parts.console.lines().count() < 20 && !parts.output.is_empty() {
        out.push_str("\nNewest output, its last lines:\n");
        for line in last_lines(&parts.output) {
            out.push_str(&format!("{line}\n"));
        }
    }
    if out.len() > MOST {
        // (The last whole character at or before `MOST`, by hand:
        // `floor_char_boundary` is newer than the workspace's rust-version.)
        let mut cut = MOST;
        while !out.is_char_boundary(cut) {
            cut -= 1;
        }
        out.truncate(cut);
        out.push_str("\n[cut here]\n");
    }
    out
}

/// This Windows, by its build.
fn windows() -> String {
    use windows_sys::Win32::System::Registry::HKEY_LOCAL_MACHINE;
    const KEY: &str = "SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion";
    let text = |name: &str| super::pcchecks::reg_text(HKEY_LOCAL_MACHINE, KEY, name).unwrap_or_default();
    let part = super::pcchecks::reg_dword(HKEY_LOCAL_MACHINE, KEY, "UBR").unwrap_or(0);
    format!("build {}.{part} {} {}", text("CurrentBuild"), text("DisplayVersion"), text("EditionID"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choices() -> Choices {
        Choices {
            exe: r"D:\Games\Some Game\game.exe".into(),
            import_from: r"D:\My saves".into(),
            extra: r"CMAC_VSYNC=1; CMAC_NOTE=C:\Private\x; some words; ini.mirror_quality=medium".into(),
            ..Choices::default()
        }
    }

    #[test]
    fn choices_are_told_without_folders_or_free_text() {
        let v = values(&choices());
        assert!(!v.contains_key("exe") && !v.contains_key("import_from") && !v.contains_key("extra"));
        assert_eq!(v.get("CMAC_VSYNC").map(String::as_str), Some("1"));
        assert_eq!(v.get("ini.mirror_quality").map(String::as_str), Some("medium"));
        assert_eq!(v.get("CMAC_NOTE").map(String::as_str), Some("(set)"));
        assert!(v.contains_key("nv_rt") && v.contains_key("fsr_framegen"), "both files' choices");
        let all: String = v.iter().map(|(k, v)| format!("{k}={v} ")).collect();
        for private in ["Private", "Some Game", "My saves", "some words"] {
            assert!(!all.contains(private), "{private}: {all}");
        }
    }

    #[test]
    fn only_a_failure_is_kept() {
        assert_eq!(failure(&Ok(0)), None);
        assert_eq!(failure(&Ok(crate::launcher::CANCELLED_CODE)), None, "the player's Stop");
        assert_eq!(failure(&Ok(0xC000_0005)).as_deref(), Some("ended with exit code 0xC0000005"));
        assert_eq!(failure(&Err(anyhow::anyhow!("no game"))).as_deref(), Some("was not started: no game"));
    }

    /// The failure keeps the choices it had: a report made after they were
    /// changed says which ones were otherwise.
    #[test]
    fn a_report_tells_the_last_failure_with_its_own_choices() {
        let then = choices();
        let output = format!("{}\nthe last line\n", "a line\n".repeat(300));
        let kept = written("The game", "ended with exit code 0xC0000005", Duration::from_secs(754), "2026-12-22_16-31-10", Some("a cause"), &then, &output);
        assert!(kept.starts_with("The game ended with exit code 0xC0000005 after 12 min, on 2026-12-22_16-31-10"), "{kept}");
        assert_eq!(kept.lines().filter(|l| *l == "a line").count(), LINES - 2, "its last lines only");
        let parts = |failure: Option<String>| Parts {
            engine: "CMAC".into(),
            windows: "build 1".into(),
            pc: "a card".into(),
            checks: vec![("Page file".into(), "4 GB".into())],
            failure,
            console: "[10:00:00] one\n".into(),
            output: "two\n".into(),
        };
        let same = composed(&then, &parts(Some(kept.clone())));
        assert!(same.contains("Its choices: the same as now") && same.contains("Most likely: a cause") && same.contains("the last line"), "{same}");
        assert!(same.contains("Check: Page file: 4 GB") && same.contains("[10:00:00] one") && same.contains("Newest output, its last lines:\ntwo"), "{same}");
        let changed = Choices { extra: "CMAC_VSYNC=0".into(), ..then };
        let other = composed(&changed, &parts(Some(kept)));
        assert!(other.contains("Its choices: as now, but ") && other.contains("CMAC_VSYNC=1") && other.contains("ini.mirror_quality=medium"), "{other}");
        assert!(composed(&changed, &parts(None)).contains("Last failure: none kept"));
        // Never longer than a chat takes.
        let long = Parts { console: format!("{}\n", "x".repeat(5_000)).repeat(500), ..parts(None) };
        assert!(composed(&changed, &long).len() <= MOST + 20);
    }

    #[test]
    fn a_time_is_told_in_its_own_size() {
        for (secs, said) in [(5, "5 s"), (754, "12 min"), (7_260, "2 h 01 min")] {
            assert_eq!(time(Duration::from_secs(secs)), said);
        }
        assert!(windows().starts_with("build "));
    }
}
