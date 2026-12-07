//! `cargo xtask switches --parity`: the master plan's S0.3 parity matrix
//! (added 2026-12-06 evening). From source, every `MUD_*` switch of
//! Mudskipper's tree is paired with the `LARP_*` switch of larp's tree
//! (`nvidia/larp`) by the name after the prefix, and each row is classified:
//!
//! - `twin`: both engines read it under the same name;
//! - `counterpart: <what>`: the other engine has it by another name or
//!   elsewhere (a switch only the launcher reads, for both engines, is
//!   `counterpart: the launcher (both engines)` by itself);
//! - `hardware-only: <reason>`: it can only mean something on one engine's
//!   cards;
//! - `diagnostic`: a debugging switch (by a word of its name, or so
//!   classified), which parity does not ask for;
//! - `unclassified`: unpaired switches that were there when the matrix
//!   began (6 Dec 2026), listed in [`CLASSES`] to be classified over time.
//!
//! Classes beyond the automatic ones are kept by hand in [`CLASSES`]. The
//! matrix is written to [`MATRIX`]. The test below fails on an unpaired
//! switch that is in neither, so a new switch gets its twin or a class
//! (`cargo test --workspace`, which CI runs).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use anyhow::{Context, Result};

/// The classes kept by hand: `<NAME> <class>` a line, `#` comments.
pub const CLASSES: &str = "docs/parity-classes.txt";
/// The matrix written from source.
pub const MATRIX: &str = "docs/parity-matrix.md";
/// Where Mudskipper's switches are read, and larp's.
const MUD_DIRS: [&str; 2] = ["apps", "crates"];
const LARP_DIRS: [&str; 2] = ["nvidia/larp/apps", "nvidia/larp/crates"];
/// The launcher, shared by both engines.
const LAUNCHER: &str = "apps/mudskipper/src/launcher";
/// Words of a switch's name that make it a debugging one.
const DIAGNOSTIC_WORDS: [&str; 22] = [
    "AFTERMATH", "AUDIT", "BREADCRUMBS", "CAPTURE", "CHECKS", "DEBUG", "DRED", "DUMP", "DUMPS", "LOG", "LOGS",
    "PIX", "PROBE", "RECORD", "REPLAY", "SHOT", "SHOTS", "TRACE", "TRACY", "VALIDATE", "VALIDATION", "VERIFY",
];

/// The quoted names with `prefix` in `text` (`"MUD_X"`: a whole name in a
/// string literal, as the code reads a switch).
fn quoted(text: &str, prefix: &str) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let open = format!("\"{prefix}");
    let mut rest = text;
    while let Some(at) = rest.find(&open) {
        let tail = &rest[at + 1..];
        let len = tail.bytes().take_while(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || *b == b'_').count();
        if tail.as_bytes().get(len) == Some(&b'"') && len > prefix.len() && !tail[..len].ends_with('_') {
            found.insert(tail[..len].to_owned());
        }
        rest = &tail[len..];
    }
    found
}

/// Each name with `prefix` read under `dirs` of `root`, with the files
/// (relative, `/` between) that read it. `target` folders are left out.
fn scan(root: &Path, dirs: &[&str], prefix: &str) -> BTreeMap<String, BTreeSet<String>> {
    let mut out: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for dir in dirs {
        let walk = walkdir::WalkDir::new(root.join(dir)).into_iter().filter_entry(|e| e.file_name() != "target");
        for entry in walk.flatten().filter(|e| e.path().extension().is_some_and(|x| x == "rs")) {
            let Ok(text) = std::fs::read_to_string(entry.path()) else { continue };
            let file = entry.path().strip_prefix(root).unwrap_or(entry.path()).to_string_lossy().replace('\\', "/");
            for name in quoted(&text, prefix) {
                out.entry(name).or_default().insert(file.clone());
            }
        }
    }
    out
}

/// The classes kept by hand in `text`.
fn parse_classes(text: &str) -> BTreeMap<String, String> {
    text.lines()
        .map(|l| l.split('#').next().unwrap_or_default().trim())
        .filter_map(|l| l.split_once(char::is_whitespace))
        .map(|(name, class)| (name.to_owned(), class.trim().to_owned()))
        .filter(|(_, class)| !class.is_empty())
        .collect()
}

/// Whether a word of `name` (after its prefix) makes it a debugging switch.
fn diagnostic(name: &str) -> bool {
    name.split('_').skip(1).any(|w| DIAGNOSTIC_WORDS.contains(&w))
}

/// One row of the matrix.
#[derive(Debug, PartialEq, Eq)]
struct Row {
    mud: Option<String>,
    larp: Option<String>,
    /// `None`: unpaired and unclassified.
    class: Option<String>,
}

/// The rows for `mud` and `larp` (each name with its files) and the hand
/// classes, by the name after the prefix.
fn rows(
    mud: &BTreeMap<String, BTreeSet<String>>,
    larp: &BTreeMap<String, BTreeSet<String>>,
    classes: &BTreeMap<String, String>,
) -> Vec<Row> {
    let mut by_rest: BTreeMap<&str, (Option<&String>, Option<&String>)> = BTreeMap::new();
    for name in mud.keys() {
        by_rest.entry(&name["MUD_".len()..]).or_default().0 = Some(name);
    }
    for name in larp.keys() {
        by_rest.entry(&name["LARP_".len()..]).or_default().1 = Some(name);
    }
    by_rest
        .into_values()
        .map(|(m, l)| {
            let class = match (m, l) {
                (Some(_), Some(_)) => Some("twin".to_owned()),
                (Some(name), None) | (None, Some(name)) => {
                    let launcher_only = mud.get(name).is_some_and(|files| files.iter().all(|f| f.starts_with(LAUNCHER)));
                    classes
                        .get(name)
                        .cloned()
                        .or_else(|| launcher_only.then(|| "counterpart: the launcher (both engines)".to_owned()))
                        .or_else(|| diagnostic(name).then(|| "diagnostic".to_owned()))
                }
                (None, None) => None,
            };
            Row { mud: m.cloned(), larp: l.cloned(), class }
        })
        .collect()
}

/// The rows of this tree.
fn rows_here(root: &Path) -> Vec<Row> {
    let mud = scan(root, &MUD_DIRS, "MUD_");
    let larp = scan(root, &LARP_DIRS, "LARP_");
    let classes = parse_classes(&std::fs::read_to_string(root.join(CLASSES)).unwrap_or_default());
    rows(&mud, &larp, &classes)
}

/// The matrix in Markdown.
fn matrix(rows: &[Row]) -> String {
    let count = |class: &str| rows.iter().filter(|r| r.class.as_deref().is_some_and(|c| c.starts_with(class))).count();
    let mut out = String::from(
        "# Switch parity matrix\n\n\
         Written by `cargo xtask switches --parity` from source (the master plan's S0.3); do not edit by hand.\n\
         Classes beyond `twin`, the launcher's and the diagnostic words are kept in `docs/parity-classes.txt`.\n\n",
    );
    out.push_str(&format!(
        // engine-specific: the plan's V-3 "nothing to port" (2026-12-07).
        "{} rows: twin {}, counterpart {}, hardware-only {}, engine-specific {}, diagnostic {}, unclassified {}.\n\n",
        rows.len(),
        count("twin"),
        count("counterpart"),
        count("hardware-only"),
        count("engine-specific"),
        count("diagnostic"),
        count("unclassified") + rows.iter().filter(|r| r.class.is_none()).count()
    ));
    out.push_str("| Mudskipper | Larp | Class |\n|---|---|---|\n");
    for r in rows {
        let name = |n: &Option<String>| n.as_ref().map_or_else(|| "-".to_owned(), |n| format!("`{n}`"));
        out.push_str(&format!(
            "| {} | {} | {} |\n",
            name(&r.mud),
            name(&r.larp),
            r.class.as_deref().unwrap_or("**unclassified (new)**")
        ));
    }
    out
}

/// `cargo xtask switches --parity`: writes the matrix and says what is
/// unpaired and unclassified (an error, as in CI).
pub fn run(root: &Path) -> Result<()> {
    let rows = rows_here(root);
    std::fs::write(root.join(MATRIX), matrix(&rows)).with_context(|| format!("writing {MATRIX}"))?;
    let new: Vec<&Row> = rows.iter().filter(|r| r.class.is_none()).collect();
    println!("{MATRIX}: {} rows", rows.len());
    for r in &new {
        println!("unpaired, unclassified: {}", r.mud.as_ref().or(r.larp.as_ref()).map_or("", String::as_str));
    }
    anyhow::ensure!(
        new.is_empty(),
        "{} unpaired switches have no class: give each its twin, or a line in {CLASSES}",
        new.len()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_quoted_names_only() {
        let text = r#"var("MUD_LATE_WAIT") "MUD_" "MUD_X_" MUD_BARE "MUD_A1" format!("MUD_{x}") "LARP_KEEP""#;
        assert_eq!(quoted(text, "MUD_").into_iter().collect::<Vec<_>>(), ["MUD_A1", "MUD_LATE_WAIT"]);
        assert_eq!(quoted(text, "LARP_").into_iter().collect::<Vec<_>>(), ["LARP_KEEP"]);
    }

    #[test]
    fn rows_pair_by_the_name_after_the_prefix_and_classify() {
        let files = |f: &str| BTreeSet::from([f.to_owned()]);
        let mud = BTreeMap::from([
            ("MUD_KEEP".to_owned(), files("crates/a.rs")),
            ("MUD_DUMP_HEAPS".to_owned(), files("crates/b.rs")),
            ("MUD_RUN_GUARD".to_owned(), files("apps/mudskipper/src/launcher/x.rs")),
            ("MUD_NEW".to_owned(), files("crates/c.rs")),
            ("MUD_OLD".to_owned(), files("crates/d.rs")),
        ]);
        let larp = BTreeMap::from([("LARP_KEEP".to_owned(), files("nvidia/larp/crates/a.rs"))]);
        let classes = parse_classes("# comment\nMUD_OLD unclassified (2026-12-06 baseline)\n");
        let rows = rows(&mud, &larp, &classes);
        let class = |n: &str| {
            rows.iter().find(|r| r.mud.as_deref() == Some(n)).and_then(|r| r.class.clone()).unwrap_or_default()
        };
        assert_eq!(class("MUD_KEEP"), "twin");
        assert_eq!(class("MUD_DUMP_HEAPS"), "diagnostic");
        assert_eq!(class("MUD_RUN_GUARD"), "counterpart: the launcher (both engines)");
        assert_eq!(class("MUD_OLD"), "unclassified (2026-12-06 baseline)");
        assert_eq!(class("MUD_NEW"), "", "a new unpaired switch has no class");
        assert!(matrix(&rows).contains("| `MUD_NEW` | - | **unclassified (new)** |"));
    }

    /// CI's check (S0.3): no unpaired switch without a class in this tree.
    #[test]
    fn every_unpaired_switch_has_a_class() {
        let root = crate::workspace_root();
        if !root.join("nvidia/larp/crates").is_dir() {
            return;
        }
        let new: Vec<String> = rows_here(&root)
            .into_iter()
            .filter(|r| r.class.is_none())
            .filter_map(|r| r.mud.or(r.larp))
            .collect();
        assert!(
            new.is_empty(),
            "unpaired switches without a class (give each its twin, or a line in {CLASSES}; \
             `cargo xtask switches --parity` rewrites the matrix): {}",
            new.join(", ")
        );
    }
}
