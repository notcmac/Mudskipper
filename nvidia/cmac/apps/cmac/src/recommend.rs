//! `cmac recommend`: the settings the players' reports say work best on this
//! PC (`cmac_hle::settings::recommend`, `docs/recommended-settings.md`),
//! beside what is set now. It prints; only `--apply` writes, and then only
//! the lines printed.
//!
//! `--json` (2026-12-11) prints the same proposal as one line of JSON and
//! nothing else, and `--now KEY=VALUE` gives what is set now for a key in
//! place of the files' value: Mudskipper's launcher shows the proposal on its
//! PC Checks page ("Recommended settings for lower-end PCs") and asks this
//! program for it, so the table, its guards and its reasons are exactly
//! cmac's. The launcher writes the upscaler's mode, the output size, frame
//! generation and the console itself at every start, so it passes those.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use cmac_gpu::hwinfo::Hardware;
use cmac_hle::settings::recommend::{self, Change, Place, Proposal};

/// The title's `settings.ini`: by the title's executable (its folder's
/// `MicrosoftGame.config` names the title), else the game folder's
/// (`CMAC_GAME_DIR`), else the one title folder there is under the data
/// folder.
fn settings_file(exe: Option<&Path>) -> Result<PathBuf> {
    let cfg = cmac_core::Config::load()?;
    let dir = match exe {
        Some(exe) if exe.is_dir() => Some(exe.to_owned()),
        Some(exe) => exe.parent().map(Path::to_owned),
        None => cfg.game_dir.clone(),
    };
    if let Some(manifest) = dir.and_then(|d| std::fs::read_to_string(d.join("MicrosoftGame.config")).ok()) {
        let title = cmac_hle::runtime::Title::from_manifest(&manifest);
        return Ok(cfg.data_dir.join(format!("{:08X}", title.id)).join("settings.ini"));
    }
    let mut titles: Vec<PathBuf> = std::fs::read_dir(&cfg.data_dir)
        .map(|entries| {
            entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_dir() && p.file_name().is_some_and(|n| n.len() == 8 && n.to_string_lossy().chars().all(|c| c.is_ascii_hexdigit())))
                .collect()
        })
        .unwrap_or_default();
    match (titles.pop(), titles.is_empty()) {
        (Some(one), true) => Ok(one.join("settings.ini")),
        _ => anyhow::bail!("no title found: give the title's executable (`cmac recommend <game exe>`) or set CMAC_GAME_DIR"),
    }
}

fn cpu_line(name: Option<&str>) -> Option<String> {
    let name = name?.trim();
    (!name.is_empty()).then(|| format!("cpu            {name}"))
}

/// `--now KEY=VALUE` pairs by key (2026-12-11, for Mudskipper's launcher). A
/// pair without `=` or with no key is refused, so a mistyped one is never
/// taken for nothing set; an empty value is "nothing set" (`default`), as in
/// the files.
pub fn parse_now(pairs: &[String]) -> Result<BTreeMap<String, String>> {
    let mut now = BTreeMap::new();
    for pair in pairs {
        let Some((key, value)) = pair.split_once('=') else { anyhow::bail!("--now {pair}: expected KEY=VALUE") };
        let key = key.trim();
        anyhow::ensure!(!key.is_empty(), "--now {pair}: no key before '='");
        now.insert(key.to_owned(), value.trim().to_owned());
    }
    Ok(now)
}

/// What is set now for a key: `--now`'s value where it names the key, else
/// what `files` read (2026-12-11).
fn with_now<'a>(now: &'a BTreeMap<String, String>, files: &'a dyn Fn(Place, &str) -> String) -> impl Fn(Place, &str) -> String + 'a {
    move |place, key| now.get(key).cloned().unwrap_or_else(|| files(place, key))
}

/// A new install's values: nothing set, the console Series X.
fn nothing_set(place: Place, key: &str) -> String {
    if place == Place::Menu && key == "console" { "series-x".to_owned() } else { String::new() }
}

pub fn run(exe: Option<&Path>, apply: bool, heap: Option<Option<u32>>, json: bool, now: &BTreeMap<String, String>) -> Result<()> {
    let hw = recommend::hardware();
    let proposal = recommend::propose(hw, heap);
    let settings = settings_file(exe);
    let changes = match &settings {
        Ok(path) => recommend::changes(&proposal, &with_now(now, &recommend::current_in_files(path))),
        // Without the title's files: against a new install's (nothing set).
        Err(_) => recommend::changes(&proposal, &with_now(now, &nothing_set)),
    };
    // One line of JSON and nothing else (2026-12-11): what was printed below
    // is in it, each change with its message key and its text.
    if json {
        let applied = if apply {
            let path = settings.as_ref().map_err(|e| anyhow::anyhow!("{e:#}"))?;
            Some(recommend::apply_to_files(path, &changes).with_context(|| format!("writing {}", path.display()))?)
        } else {
            None
        };
        println!("{}", to_json(hw, &proposal, settings.as_deref().ok(), &changes, applied));
        return Ok(());
    }
    println!("this PC        {}", recommend::hardware_line(hw));
    if let Some(line) = cpu_line(crate::header::cpu_name().as_deref()) {
        println!("{line}");
    }
    println!("class          {:?}, {:?}", proposal.family, proposal.tier);
    match &settings {
        Ok(path) => println!("settings       {}", path.display()),
        Err(e) => println!("settings       not found ({e}); shown against a new install"),
    }
    if changes.is_empty() {
        println!("\nNothing to change: the settings match the recommendation for this PC.");
    } else {
        println!("\nRecommended (now -> recommended):");
    }
    for c in &changes {
        println!("  {} : {} -> {}", c.line.key, c.from, c.line.value);
        println!("      {}", cmac_core::i18n::text(c.line.why));
        println!("      [{}]", c.line.evidence);
        if c.line.key == "console" {
            println!("      (the series-s.cmd and series-x.cmd launchers name the console themselves: start {}.cmd)", c.line.value);
        }
    }
    if !proposal.advice.is_empty() {
        println!("\n{}", cmac_core::i18n::text("recommend.advice"));
        for a in &proposal.advice {
            println!("  - {}", a.text());
        }
    }
    if !apply {
        if !changes.is_empty() {
            println!("\nNothing was changed. `cmac recommend --apply` writes these lines; F10 has the same under \"{}\".", cmac_core::i18n::text("recommend.row.label"));
        }
        return Ok(());
    }
    let path = settings?;
    let n = recommend::apply_to_files(&path, &changes).with_context(|| format!("writing {}", path.display()))?;
    println!("\n{n} written to {} and the menu's file beside it. A variable or launcher option that sets the same thing still goes first.", path.display());
    Ok(())
}

/// `s` as a JSON string, quotes included (2026-12-11).
fn json_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if u32::from(c) < 0x20 => out.push_str(&format!("\\u{:04x}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The proposal as one line of JSON (2026-12-11, `--json`): this PC, the
/// table's class, the settings file read (`null`: none found), each change
/// (where its key is kept, the key, the value now and the one proposed, the
/// reason's message key and text, and its evidence), the advice's texts,
/// and how many lines were written (`null` without `--apply`).
fn to_json(hw: &Hardware, p: &Proposal, settings: Option<&Path>, changes: &[Change], applied: Option<usize>) -> String {
    let display = hw.display.map_or_else(|| "null".to_owned(), |d| json_text(&format!("{}x{}", d.width, d.height)));
    let hardware = format!(
        "{{\"line\":{},\"gpu\":{},\"vram_mb\":{},\"ram_gb\":{},\"threads\":{},\"os\":{},\"display\":{display}}}",
        json_text(&recommend::hardware_line(hw)),
        json_text(&hw.gpu),
        hw.vram_mb,
        hw.ram_gb,
        hw.threads,
        json_text(hw.os.name()),
    );
    let changes: Vec<String> = changes
        .iter()
        .map(|c| {
            format!(
                "{{\"place\":{},\"key\":{},\"from\":{},\"to\":{},\"why\":{},\"reason\":{},\"evidence\":{}}}",
                json_text(match c.line.place {
                    Place::Settings => "settings",
                    Place::Menu => "menu",
                }),
                json_text(c.line.key),
                json_text(&c.from),
                json_text(c.line.value),
                json_text(c.line.why),
                json_text(cmac_core::i18n::text(c.line.why)),
                json_text(c.line.evidence),
            )
        })
        .collect();
    let advice: Vec<String> = p.advice.iter().map(|a| json_text(&a.text())).collect();
    format!(
        "{{\"version\":1,\"hardware\":{hardware},\"family\":{},\"tier\":{},\"settings\":{},\"changes\":[{}],\"advice\":[{}],\"applied\":{}}}",
        json_text(&format!("{:?}", p.family)),
        json_text(&format!("{:?}", p.tier)),
        settings.map_or_else(|| "null".to_owned(), |s| json_text(&s.to_string_lossy())),
        changes.join(","),
        advice.join(","),
        applied.map_or_else(|| "null".to_owned(), |n| n.to_string()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use cmac_gpu::hwinfo::{Display, Os, Vendor};

    #[test]
    fn recommend_names_the_processor_when_available() {
        let model = "Intel(R) Core(TM) Ultra 7 258V";
        assert_eq!(
            cpu_line(Some(model)).as_deref(),
            Some("cpu            Intel(R) Core(TM) Ultra 7 258V")
        );
        assert_eq!(cpu_line(Some("   ")), None);
        assert_eq!(cpu_line(None), None);
    }

    fn rtx_4060() -> Hardware {
        Hardware {
            gpu: "NVIDIA GeForce RTX 4060".to_owned(),
            vendor: Vendor::Nvidia,
            vram_mb: 8192,
            ram_gb: 32,
            threads: 16,
            os: Os::Windows11,
            display: Some(Display { width: 2560, height: 1440, refresh_hz: 144, hdr: false }),
        }
    }

    /// `--now` (2026-12-11): pairs by key, an empty value kept as nothing
    /// set, a pair without `=` or a key refused.
    #[test]
    fn now_pairs_are_read_by_key_and_bad_ones_refused() {
        let now = parse_now(&["upscaler_mode=performance".to_owned(), " console = series-s ".to_owned(), "resolution=".to_owned()]).expect("read");
        assert_eq!(now.get("upscaler_mode").map(String::as_str), Some("performance"));
        assert_eq!(now.get("console").map(String::as_str), Some("series-s"));
        assert_eq!(now.get("resolution").map(String::as_str), Some(""));
        assert!(parse_now(&["upscaler_mode".to_owned()]).is_err());
        assert!(parse_now(&["=balanced".to_owned()]).is_err());
    }

    /// What `--now` names goes before the files; the rest is the files'
    /// (2026-12-11): an 8 GB card whose launcher already has Series S and
    /// balanced is left nothing to change, one at performance gets that line.
    #[test]
    fn now_values_go_before_the_files() {
        let p = recommend::propose(&rtx_4060(), None);
        let keys = |list: &[Change]| list.iter().map(|c| c.line.key).collect::<Vec<_>>();
        let set = parse_now(&["console=series-s".to_owned(), "upscaler_mode=balanced".to_owned()]).expect("read");
        assert!(recommend::changes(&p, &with_now(&set, &nothing_set)).is_empty());
        let set = parse_now(&["console=series-s".to_owned(), "upscaler_mode=performance".to_owned()]).expect("read");
        let list = recommend::changes(&p, &with_now(&set, &nothing_set));
        assert_eq!(keys(&list), ["upscaler_mode"]);
        assert_eq!(list[0].from, "performance");
        // Nothing named: the files' (here a new install's) values.
        let list = recommend::changes(&p, &with_now(&BTreeMap::new(), &nothing_set));
        assert_eq!(keys(&list), ["console", "upscaler_mode"]);
    }

    /// `--json` (2026-12-11): one line, every change with its place, key,
    /// values and reason, text escaped, and the file read.
    #[test]
    fn the_json_is_one_line_with_every_change() {
        let hw = rtx_4060();
        let p = recommend::propose(&hw, None);
        let list = recommend::changes(&p, &nothing_set);
        let json = to_json(&hw, &p, Some(Path::new("C:\\cmac \"data\"\\7952987A\\settings.ini")), &list, None);
        assert!(!json.contains('\n'), "{json}");
        assert!(json.starts_with("{\"version\":1,") && json.ends_with('}'), "{json}");
        assert!(json.contains("\"gpu\":\"NVIDIA GeForce RTX 4060\",\"vram_mb\":8192"), "{json}");
        assert!(json.contains("\"display\":\"2560x1440\""), "{json}");
        assert!(json.contains("\"tier\":\"Gb8\""), "{json}");
        assert!(json.contains("{\"place\":\"menu\",\"key\":\"console\",\"from\":\"series-x\",\"to\":\"series-s\",\"why\":\"recommend.why.console_s\""), "{json}");
        assert!(json.contains("\"key\":\"upscaler_mode\",\"from\":\"default\",\"to\":\"balanced\""), "{json}");
        assert!(json.contains("\"settings\":\"C:\\\\cmac \\\"data\\\"\\\\7952987A\\\\settings.ini\""), "{json}");
        assert!(json.contains("\"applied\":null"), "{json}");
        // No file, no display: nulls.
        let mut bare = hw.clone();
        bare.display = None;
        let json = to_json(&bare, &p, None, &[], Some(0));
        assert!(json.contains("\"display\":null") && json.contains("\"settings\":null") && json.contains("\"changes\":[]") && json.contains("\"applied\":0"), "{json}");
    }

    #[test]
    fn control_characters_are_escaped() {
        assert_eq!(json_text("a\"b\\c\nd\te\u{1}"), "\"a\\\"b\\\\c\\nd\\te\\u0001\"");
        assert_eq!(json_text("RTX · 8 GB"), "\"RTX · 8 GB\"");
    }
}
