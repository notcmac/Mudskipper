//! Why a graphics profile was not imported: which of its values is wrong and
//! what it may be (2026-12-22).
//!
//! The behaviour is vodka's (skuza-oss/vodka, v0.9.0, GPL-3.0-or-later): its
//! import names the setting and the reason. Written anew here for this
//! launcher's own file (`.mudprofile`: `Mudskipper graphics 2`, the name, a
//! line of numbers, the frame cap, then `key=value` lines), of which only
//! "Invalid graphics profile." was said.
//!
//! Asked only once a file was refused (`window::profiles::Picture::decode`
//! decides that, and stays the one that does); the window gives the places
//! and their choices as it has them ([`Layout`]), so there is no second list
//! of them here.

use std::path::Path;

/// The most bytes a profile's file has (`window::profiles::read_profile`).
const MOST: u64 = 16_384;

/// One of the numbers of the third line: what it sets, and its choices.
pub(super) struct Place {
    pub(super) name: &'static str,
    pub(super) least: usize,
    /// How many there are: the last is one less.
    pub(super) choices: usize,
}

/// What a profile's file may hold.
pub(super) struct Layout<'a> {
    pub(super) numbers: Vec<Place>,
    /// How many draw distances there are (`draw=`).
    pub(super) draws: usize,
    /// How an experimental setting's line begins.
    pub(super) prefix: &'a str,
    /// An experimental setting's name for the player and its choices, by its
    /// key; `None` for one a profile does not carry.
    pub(super) experimental: &'a dyn Fn(&str) -> Option<(&'static str, &'static [&'static str])>,
}

/// Why the file `path` is no profile, in plain words.
///
/// (Called by the window's Import where it refuses a file:
/// `window::profiles::why_not`.)
pub(super) fn why_not_file(path: &Path, layout: &Layout<'_>) -> Option<String> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) => return Some(format!("The file could not be opened: {e}")),
    };
    if !meta.is_file() {
        return Some("It is not a file.".into());
    }
    if meta.len() > MOST {
        return Some(format!("The file is too large for a profile ({} KB; a profile has 16 KB at most).", meta.len().div_ceil(1024)));
    }
    match std::fs::read(path) {
        Ok(bytes) => match String::from_utf8(bytes) {
            Ok(text) => why_not(&text, layout),
            Err(_) => Some("The file is not plain text, so it is no profile or it was damaged.".into()),
        },
        Err(e) => Some(format!("The file could not be opened: {e}")),
    }
}

/// Why `text` is no profile, in plain words: the first thing wrong with it.
/// `None` where nothing is found.
pub(super) fn why_not(text: &str, layout: &Layout<'_>) -> Option<String> {
    wrong(text, layout).err()
}

fn wrong(text: &str, layout: &Layout<'_>) -> Result<(), String> {
    let mut lines = text.lines();
    let first = lines.next().unwrap_or("");
    let later = match first.strip_prefix("Mudskipper graphics ").map(|n| n.trim().parse::<u32>()) {
        Some(Ok(1)) => false,
        Some(Ok(2)) => true,
        Some(Ok(n)) if n > 2 => return Err("It was saved by a newer version of Mudskipper. Update Mudskipper, then import it again.".into()),
        _ if text.trim().is_empty() => return Err("The file is empty.".into()),
        _ => return Err("It is not a Mudskipper graphics profile (its first line does not say so).".into()),
    };
    let name = lines.next().ok_or_else(|| ends_before("its name (line 2)"))?.trim();
    match name.chars().count() {
        0 => return Err("Line 2, the profile's name, is empty.".into()),
        n if n > 32 => return Err(format!("Line 2, the profile's name, is too long ({n} letters; 32 at most).")),
        _ if name.chars().any(char::is_control) => return Err("Line 2, the profile's name, has letters that cannot be shown.".into()),
        _ => {}
    }
    let numbers: Vec<&str> = lines.next().ok_or_else(|| ends_before("its settings (line 3)"))?.split_ascii_whitespace().collect();
    for (n, (place, value)) in layout.numbers.iter().zip(&numbers).enumerate() {
        let last = place.choices.saturating_sub(1);
        if !value.parse::<usize>().is_ok_and(|v| (place.least..=last).contains(&v)) {
            return Err(format!("Line 3, value {}, {}: \"{}\" is none of its choices ({} to {last}).", n + 1, place.name, short(value), place.least));
        }
    }
    match (numbers.len(), layout.numbers.len()) {
        (has, wants) if has < wants => {
            return Err(format!("Line 3 has {has} values where {wants} belong: {} and what follows it are missing.", layout.numbers[has].name));
        }
        (has, wants) if has > wants => return Err(format!("Line 3 has {has} values where {wants} belong.")),
        _ => {}
    }
    let cap = lines.next().ok_or_else(|| ends_before("the frame rate limit (line 4)"))?;
    let plain = cap.len() <= 16 && cap.bytes().all(|b| b.is_ascii_digit() || b == b'.');
    if !plain || !cap.parse::<f64>().is_ok_and(|ms| (0.0..=1000.0).contains(&ms)) {
        return Err(format!("Line 4, the frame rate limit: \"{}\" is not a number of milliseconds from 0 to 1000.", short(cap)));
    }
    let mut seen: Vec<&str> = Vec::new();
    for (n, line) in lines.enumerate() {
        let n = n + 5;
        if !later {
            return Err(format!("Line {n} does not belong in a profile of the first kind, which ends at line 4."));
        }
        let (key, value) = line.split_once('=').ok_or_else(|| format!("Line {n} is no setting: \"{}\".", short(line)))?;
        let twice = seen.contains(&key);
        let name = if key == "draw" {
            if !value.parse::<usize>().is_ok_and(|v| v < layout.draws) {
                return Err(format!("Line {n}, Draw distance: \"{}\" is none of its choices (0 to {}).", short(value), layout.draws.saturating_sub(1)));
            }
            "Draw distance"
        } else if key == "experimental" {
            if value != "1" {
                return Err(format!("Line {n}, experimental: \"{}\" is not 1.", short(value)));
            }
            "experimental"
        } else {
            let known = key.strip_prefix(layout.prefix).and_then(|key| (layout.experimental)(key));
            let (name, choices) = known.ok_or_else(|| format!("Line {n}: \"{}\" is no setting a graphics profile has.", short(key)))?;
            if !choices.contains(&value) {
                return Err(format!("Line {n}, {name}: \"{}\" is none of its choices ({}).", short(value), choices.join(", ")));
            }
            if !seen.contains(&"experimental") {
                return Err(format!("Line {n}, {name}: the line experimental=1 is missing before it."));
            }
            name
        };
        if twice {
            return Err(format!("Line {n}, {name}, is there twice."));
        }
        seen.push(key);
    }
    Ok(())
}

fn ends_before(what: &str) -> String {
    format!("The file ends before {what}.")
}

/// `text` as a message shows it: its first letters, none that cannot be seen.
fn short(text: &str) -> String {
    let mut out: String = text.chars().filter(|c| !c.is_control()).take(40).collect();
    if text.chars().count() > 40 {
        out.push_str("...");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn place(name: &'static str, least: usize, choices: usize) -> Place {
        Place { name, least, choices }
    }

    fn told(text: &str) -> Option<String> {
        let experimental = |key: &str| (key == "grass").then_some(("Grass", &["low", "high"][..]));
        let layout =
            Layout { numbers: vec![place("Upscaler quality", 0, 6), place("Frames shown", 2, 5), place("Texture detail", 0, 3)], draws: 4, prefix: "ini.", experimental: &experimental };
        why_not(text, &layout)
    }

    #[test]
    fn a_whole_profile_has_nothing_wrong() {
        assert_eq!(told("Mudskipper graphics 1\nmine\n5 2 0\n16.667\n"), None);
        assert_eq!(told("Mudskipper graphics 2\nmine\n0 4 2\n0\ndraw=3\nexperimental=1\nini.grass=high\n"), None);
    }

    #[test]
    fn the_wrong_value_is_named_with_its_choices() {
        let head = "Mudskipper graphics 2\nmine\n0 2 0\n0\n";
        for (text, parts) in [
            ("Mudskipper graphics 2\nmine\n6 2 0\n0\n".to_owned(), ["Line 3, value 1", "Upscaler quality: \"6\"", "(0 to 5)"]),
            ("Mudskipper graphics 2\nmine\n0 1 0\n0\n".to_owned(), ["Line 3, value 2", "Frames shown: \"1\"", "(2 to 4)"]),
            ("Mudskipper graphics 2\nmine\n0 2 high\n0\n".to_owned(), ["Line 3, value 3", "Texture detail: \"high\"", "(0 to 2)"]),
            ("Mudskipper graphics 2\nmine\n0 2\n0\n".to_owned(), ["has 2 values where 3", "Texture detail", "missing"]),
            ("Mudskipper graphics 2\nmine\n0 2 0 1\n0\n".to_owned(), ["Line 3", "4 values", "3 belong"]),
            ("Mudskipper graphics 2\nmine\n0 2 0\n1e3\n".to_owned(), ["Line 4", "\"1e3\"", "0 to 1000"]),
            (format!("{head}draw=4\n"), ["Line 5", "Draw distance: \"4\"", "(0 to 3)"]),
            (format!("{head}experimental=1\nini.grass=ultra\n"), ["Line 6", "Grass: \"ultra\"", "(low, high)"]),
            (format!("{head}ini.grass=low\n"), ["Line 5", "Grass", "experimental=1 is missing"]),
            (format!("{head}draw=1\ndraw=1\n"), ["Line 6", "Draw distance", "twice"]),
            (format!("{head}exe=C:\\a\n"), ["Line 5", "\"exe\"", "no setting a graphics profile has"]),
        ] {
            let said = told(&text).unwrap_or_default();
            assert!(parts.iter().all(|part| said.contains(part)), "{text:?} => {said}");
        }
    }

    #[test]
    fn another_kind_of_file_is_told_as_one() {
        for (text, part) in [
            ("", "empty"),
            ("{\"launch\": {}}", "not a Mudskipper graphics profile"),
            ("Mudskipper graphics 3\nmine\n", "newer version"),
            ("Mudskipper graphics 2\n", "ends before its name"),
            ("Mudskipper graphics 2\n \n", "is empty"),
            ("Mudskipper graphics 2\nmine\n", "ends before its settings"),
            ("Mudskipper graphics 1\nmine\n0 2 0\n0\ndraw=1\n", "Line 5"),
        ] {
            let said = told(text).unwrap_or_default();
            assert!(said.contains(part), "{text:?} => {said}");
        }
        let long = format!("Mudskipper graphics 2\n{}\n", "a".repeat(33));
        assert!(told(&long).unwrap().contains("33 letters"));
        // What it holds is shown short.
        assert!(told(&format!("Mudskipper graphics 2\nmine\n{} 2 0\n0\n", "9".repeat(500))).unwrap().len() < 200);
    }

    #[test]
    fn a_file_that_cannot_be_read_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let layout = Layout { numbers: Vec::new(), draws: 1, prefix: "ini.", experimental: &|_| None };
        let of = |path: &Path| why_not_file(path, &layout).unwrap_or_default();
        assert!(of(dir.path()).contains("not a file"));
        assert!(of(&dir.path().join("gone.mudprofile")).contains("could not be opened"));
        let path = dir.path().join("a.mudprofile");
        std::fs::write(&path, [0xFF, 0xFE, 0x00, 0xD8]).unwrap();
        assert!(of(&path).contains("not plain text"));
        std::fs::write(&path, vec![b'a'; 20_000]).unwrap();
        assert!(of(&path).contains("too large"));
    }
}
