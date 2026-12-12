//! The NVIDIA engine's own name (2026-12-12): `cargo xtask engine-names <path>...` writes, in the files under
//! each path and in their file and folder names, the CMAC Engine's name where the name of the project it was
//! built from stood, in each case as written: `larp` becomes `cmac`, `Larp` `Cmac`, `LARP` `CMAC` (`larp.exe`,
//! `nvidia/larp`, the `larp-*` crates and their `larp_*` paths, the `LARP_*` switches, log, file and folder
//! names, the shaders' metadata).
//!
//! The user, 2026-12-12: "in the files change any call to larp or any mention of larp to cmac", "remove any
//! mention of larp even from a local data perspective and when doing pipelines etc etc or anything shaders
//! anuything, even crash logs or console logs", and earlier "clean up github of any mention of larp just credit
//! it as a source". So the credits stay as they are written ([`KEPT`]): the upstream project's own name and
//! links (`LarpCity`, `larpcity/larp`, any URL), the projects named after it (`larp-amd`), and the Mudskipper
//! engine's `MUD_AMD_LARP_LIGHT` (Mud's AMD engine is never renamed). A few phrases that mean the upstream
//! project name it ([`PHRASES`]): "upstream larp" becomes "upstream LarpCity", as the project's notes say it
//! since 2026-12-11. Licence and credit files are left as they are ([`LEFT_FILES`]), and so are binary files,
//! build output (`target`), `.git` and vendored sources (`third-party`).
//!
//! Run once on this tree (2026-12-12), and before each upstream sync on the upstream checkout, so its files
//! meet ours under the same names in the three-way merge. `--dry-run` counts without writing.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

/// The name replaced, in lower case.
const OLD: &str = "larp";

/// The letters it becomes, one for each of [`OLD`]'s, the case of each kept.
const NEW: [char; 4] = ['c', 'm', 'a', 'c'];

/// A word holding one of these (any case) is left as written: the upstream project, its links, its remotes
/// and the projects and people named after it are credits (CNF-Larp, DropItLikeItsHot's `larp-dilih`, the
/// GitHub user `larping-clanker`, VIda-LARP, sov87's `larp-weather-fix`, GIMZZY's `GimzzyLarpSrc`);
/// `MUD_AMD_LARP_LIGHT` is a switch of Mud's AMD engine.
const KEPT: [&str; 14] = [
    "larpcity",
    // (Its first home's repository, gamingwithhomie/larp, in any form; 2026-12-12.)
    "gamingwithhomie",
    "larp-amd",
    "://",
    "github.com",
    "mud_amd_larp_light",
    "cnf-larp",
    "larp-dilih",
    "larping",
    "vida-larp",
    "larp-weather-fix",
    "gimzzylarpsrc",
    "larp-github",
    "forge-larp",
];

/// A line holding this (any case) names credits and is left as written: the launcher's Info page credit,
/// "larp (gamingwithhomie, now larpcity) and VIctory".
const CREDIT_LINE: &str = "credits";

/// Phrases that mean the upstream project, written with its name before anything else is replaced.
const PHRASES: [(&str, &str); 18] = [
    // The NVIDIA engine's name before the CMAC Engine (2026-12-12).
    ("Larp+", "CMAC"),
    ("upstream larp", "upstream LarpCity"),
    ("Upstream larp", "Upstream LarpCity"),
    // (The project's notes say "LarpCity" for its main build, 2026-12-11.)
    ("stock larp", "LarpCity"),
    ("larp upstream", "LarpCity upstream"),
    ("larp-derived", "LarpCity-derived"),
    ("larp fork", "LarpCity fork"),
    ("Larp fork", "LarpCity fork"),
    // Its pull requests and its releases, which the first run wrote as the CMAC Engine's (2026-12-12: a
    // credit is the upstream project's, so these name it).
    ("larp PR #", "LarpCity PR #"),
    ("larp's PR #", "LarpCity's PR #"),
    ("larp #", "LarpCity #"),
    ("larp's official AMD release", "LarpCity's official AMD release"),
    ("larp's own AMD", "LarpCity's own AMD"),
    ("larp's AMD release", "LarpCity's AMD release"),
    ("larp's release/", "LarpCity's release/"),
    ("larp's v1", "LarpCity's v1"),
    ("larp v1", "LarpCity v1"),
    ("larp 1.", "LarpCity 1."),
];

/// Files left as they are by name (any case, by how the name begins): licences and credits.
const LEFT_FILES: [&str; 4] = ["license", "copying", "credits", "notice"];

/// Folders never entered.
const LEFT_FOLDERS: [&str; 4] = ["target", ".git", "third-party", "node_modules"];

/// This tool's own source, whose words name what it replaces.
const OWN_SOURCE: &str = "engine_names.rs";

/// The characters of a word for [`KEPT`]: a name, a path or a link.
fn in_word(c: char) -> bool {
    c.is_alphanumeric() || "_-.:/#@%?=&~+".contains(c)
}

/// `text` with the engine's name in place of the old one, line by line ([`rename_line`]).
pub(crate) fn rename_text(text: &str) -> String {
    text.split_inclusive('\n').map(rename_line).collect()
}

/// `line` with the engine's name in place of the old one, after [`PHRASES`], but for [`KEPT`] words and
/// lines that name credits ([`CREDIT_LINE`]).
fn rename_line(line: &str) -> String {
    if line.to_ascii_lowercase().contains(CREDIT_LINE) {
        return line.to_owned();
    }
    let mut text = line.to_owned();
    for (from, to) in PHRASES {
        if text.contains(from) {
            text = replace_phrase(&text, from, to);
        }
    }
    let lower = text.to_ascii_lowercase();
    if !lower.contains(OLD) {
        return text;
    }
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while let Some(found) = lower[at..].find(OLD) {
        let start = at + found;
        let end = start + OLD.len();
        out.push_str(&text[at..start]);
        let word_start = text[..start].rfind(|c: char| !in_word(c)).map_or(0, |i| i + text[i..].chars().next().map_or(1, char::len_utf8));
        let word_end = text[end..].find(|c: char| !in_word(c)).map_or(text.len(), |i| end + i);
        let word = &lower[word_start..word_end];
        if KEPT.iter().any(|k| word.contains(k)) {
            out.push_str(&text[start..end]);
        } else {
            out.extend(text[start..end].chars().zip(NEW).map(|(was, new)| if was.is_ascii_uppercase() { new.to_ascii_uppercase() } else { new }));
        }
        at = end;
    }
    out.push_str(&text[at..]);
    out
}

/// `text` with `from` replaced by `to` where it begins a word: not inside a longer name or path
/// (`larpcity/larp #1` keeps its credit; 2026-12-12).
fn replace_phrase(text: &str, from: &str, to: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while let Some(found) = text[at..].find(from) {
        let start = at + found;
        let begins = text[..start].chars().next_back().is_none_or(|c| !in_word(c));
        out.push_str(&text[at..start]);
        out.push_str(if begins { to } else { from });
        at = start + from.len();
    }
    out.push_str(&text[at..]);
    out
}

/// What [`run`] changed or would change.
#[derive(Default, Debug)]
struct Counts {
    files: usize,
    renamed: usize,
    skipped_binary: usize,
}

/// Whether `path`'s file is left alone by its name.
fn left_file(path: &Path) -> bool {
    let name = path.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    name == OWN_SOURCE || LEFT_FILES.iter().any(|l| name.starts_with(l))
}

/// The files and folders under `root` (with `root`), outside [`LEFT_FOLDERS`].
fn walk(root: &Path) -> Vec<(PathBuf, bool)> {
    let mut found = Vec::new();
    let mut walker = walkdir::WalkDir::new(root).into_iter();
    while let Some(entry) = walker.next() {
        let Ok(entry) = entry else { continue };
        let dir = entry.file_type().is_dir();
        if dir && entry.depth() > 0 && LEFT_FOLDERS.iter().any(|l| entry.file_name().eq_ignore_ascii_case(l)) {
            walker.skip_current_dir();
            continue;
        }
        found.push((entry.into_path(), dir));
    }
    found
}

/// Renames in the text of every file under `roots`, then in their file and folder names (deepest first);
/// prints what it changed. With `dry_run`, only counts.
pub(crate) fn run(roots: &[PathBuf], dry_run: bool) -> Result<()> {
    let mut counts = Counts::default();
    let mut paths = Vec::new();
    for root in roots {
        anyhow::ensure!(root.exists(), "{} is not there", root.display());
        paths.extend(walk(root));
    }
    for (path, dir) in &paths {
        if *dir || left_file(path) {
            continue;
        }
        let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
        let Ok(text) = std::str::from_utf8(&bytes) else {
            counts.skipped_binary += 1;
            continue;
        };
        if text.contains('\0') {
            counts.skipped_binary += 1;
            continue;
        }
        let renamed = rename_text(text);
        if renamed != text {
            counts.files += 1;
            if !dry_run {
                std::fs::write(path, renamed).with_context(|| format!("writing {}", path.display()))?;
            }
        }
    }
    // Names, the deepest first so a folder is renamed after what it holds.
    let mut named: Vec<&PathBuf> = paths
        .iter()
        .map(|(p, _)| p)
        .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().to_ascii_lowercase().contains(OLD)) && !left_file(p))
        .collect();
    named.sort_by_key(|p| std::cmp::Reverse(p.components().count()));
    for path in named {
        let name = path.file_name().expect("named").to_string_lossy();
        let new = rename_text(&name);
        if new == name {
            continue;
        }
        let to = path.with_file_name(&new);
        anyhow::ensure!(!to.exists(), "{} would be renamed onto {}, which is there", path.display(), to.display());
        counts.renamed += 1;
        if !dry_run {
            std::fs::rename(path, &to).with_context(|| format!("renaming {} to {}", path.display(), to.display()))?;
        }
    }
    println!(
        "{} {} files' text, {} names; {} binary files left as they are",
        if dry_run { "would change" } else { "changed" },
        counts.files,
        counts.renamed,
        counts.skipped_binary
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_case_of_the_name_becomes_the_engines() {
        assert_eq!(rename_text("larp.exe nv-profile"), "cmac.exe nv-profile");
        assert_eq!(rename_text("LARP_CARD_TIMES=1"), "CMAC_CARD_TIMES=1");
        assert_eq!(rename_text("struct Larp { exe }"), "struct Cmac { exe }");
        assert_eq!(rename_text("larp_gpu::host: device"), "cmac_gpu::host: device");
        assert_eq!(rename_text(r"nvidia\larp\target\release\larp.exe"), r"nvidia\cmac\target\release\cmac.exe");
        assert_eq!(rename_text("nvidia/larp/crates/larp-gpu/src"), "nvidia/cmac/crates/cmac-gpu/src");
        assert_eq!(rename_text("md_str(\"larp\")"), "md_str(\"cmac\")");
        assert_eq!(rename_text("Engine::Larp => \"larp\","), "Engine::Cmac => \"cmac\",");
        assert_eq!(rename_text("larp's own"), "cmac's own");
        assert_eq!(rename_text("no name here"), "no name here");
    }

    /// The credits stay as written.
    #[test]
    fn the_sources_credits_and_links_are_kept() {
        for kept in [
            "LarpCity's main",
            "(larpcity/larp, GPL-3.0-or-later)",
            "larpcity/larp #3096 by eipastel",
            "https://github.com/gamingwithhomie/larp.git",
            "git.larpcity.xyz/larpcity/larp",
            "larp-amd 9e3068f, #80",
            "MUD_AMD_LARP_LIGHT=0",
            "(CNF-Larp, GPL-3.0)",
            "DropItLikeItsHot (RicerBoy, larp-dilih, GPL-3.0-or-later)",
            "`larping-clanker/fix/release-card-wait-timeout`",
            "sov87/larp-weather-fix",
            "\"launcher.info.credits.built\": \"larp (gamingwithhomie, now larpcity) and VIctory\",\n",
        ] {
            assert_eq!(rename_text(kept), kept);
        }
        assert_eq!(rename_text("LarpCity's larp-gpu"), "LarpCity's cmac-gpu", "a credit beside our own names");
    }

    #[test]
    fn phrases_that_mean_the_upstream_project_name_it() {
        assert_eq!(rename_text("since upstream larp #5457"), "since upstream LarpCity #5457");
        assert_eq!(rename_text("Larp+ NVIDIA"), "CMAC NVIDIA");
        assert_eq!(rename_text("from stock larp"), "from LarpCity");
        assert_eq!(rename_text("the Bandaid larp fork's pack"), "the Bandaid LarpCity fork's pack");
        // Its pull requests, repository and releases (2026-12-12).
        assert_eq!(rename_text("the pruning (larp PR #3896) and larp #1554"), "the pruning (LarpCity PR #3896) and LarpCity #1554");
        assert_eq!(rename_text("gamingwithhomie/larp PR #591"), "gamingwithhomie/larp PR #591");
        assert_eq!(rename_text("larpcity/larp #3096 by eipastel"), "larpcity/larp #3096 by eipastel");
        assert_eq!(rename_text("larp's official AMD release, larp v1.3.1 and larp 1.2.2"), "LarpCity's official AMD release, LarpCity v1.3.1 and LarpCity 1.2.2");
        assert_eq!(rename_text("the larp.exe of larp's v1.3.1"), "the cmac.exe of LarpCity's v1.3.1");
    }

    /// A second run changes nothing, and text beside the name (other scripts) is kept.
    #[test]
    fn a_second_run_changes_nothing_and_other_text_is_kept() {
        let text = "é larp ü LARP_X larpcity/larp ñ\r\n";
        let once = rename_text(text);
        assert_eq!(once, "é cmac ü CMAC_X larpcity/larp ñ\r\n");
        assert_eq!(rename_text(&once), once);
    }

    #[test]
    fn licences_credits_and_this_file_are_left() {
        for left in ["LICENSE", "LICENSE-MIT", "CREDITS.md", "engine_names.rs", "NOTICE"] {
            assert!(left_file(Path::new(left)), "{left}");
        }
        assert!(!left_file(Path::new("larp.rs")));
    }

    /// On a small tree: text and names, the folder after what it holds, binary files kept.
    #[test]
    fn a_tree_is_renamed_names_and_text() {
        let root = std::env::temp_dir().join(format!("xtask-engine-names-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let engine = root.join("larp");
        std::fs::create_dir_all(engine.join("crates").join("larp-gpu")).unwrap();
        std::fs::create_dir_all(engine.join("target")).unwrap();
        std::fs::write(engine.join("crates").join("larp-gpu").join("lib.rs"), "use larp_core; // LarpCity #1\n").unwrap();
        std::fs::write(engine.join("target").join("larp.txt"), "larp").unwrap();
        std::fs::write(engine.join("blob.bin"), [0u8, b'l', b'a', b'r', b'p']).unwrap();
        std::fs::write(engine.join("LICENSE"), "larp").unwrap();
        run(std::slice::from_ref(&engine), false).unwrap();
        let moved = root.join("cmac");
        assert_eq!(std::fs::read_to_string(moved.join("crates").join("cmac-gpu").join("lib.rs")).unwrap(), "use cmac_core; // LarpCity #1\n");
        assert_eq!(std::fs::read_to_string(moved.join("target").join("larp.txt")).unwrap(), "larp", "build output is not entered");
        assert_eq!(std::fs::read(moved.join("blob.bin")).unwrap(), [0u8, b'l', b'a', b'r', b'p']);
        assert_eq!(std::fs::read_to_string(moved.join("LICENSE")).unwrap(), "larp");
        assert!(!engine.exists());
        let _ = std::fs::remove_dir_all(&root);
    }
}
