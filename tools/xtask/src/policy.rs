//! Rule #1, statically: the repository only ever contains small text files
//! that we wrote. See docs/asset-policy.md.
//!
//! This is an allowlist, not a blocklist: a file passes only if its name is
//! on the list, it is not too big, it is text, and it does not smuggle data
//! inside text (long hex/base64 runs).

use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result, bail};

use crate::private_data;

// (The translator's one file is 570 KiB of source.)
const MAX_FILE_SIZE: usize = 640 * 1024;
const MAX_ENCODED_RUN: usize = 512;

// "iss": the setup wizard's Inno Setup script (`tools/installer/mudskipper.iss`,
// 2026-12-18), plain text like the PowerShell that builds it.
const ALLOWED_EXTENSIONS: &[&str] = &[
    "rs", "toml", "md", "txt", "lock", "yml", "yaml", "json", "hlsl", "hlsli", "ps1", "cmd", "sh",
    "iss", "js",
];

/// The CMAC Engine's own workspace, checked like the rest (until 2026-12-30 it
/// was left out). Its text files have more kinds, allowed there alone: C and
/// C++ sources of the libraries it builds, its Python tools, `.in` and `.ini`
/// text its tests read, `.mk` source lists, and the declarations beside its
/// shaders (`.views`, `.interface`, `.promoted`).
const ENGINE: &str = "nvidia/cmac/";
const ENGINE_EXTENSIONS: &[&str] = &[
    "c", "h", "cpp", "py", "in", "ini", "mk", "views", "interface", "promoted",
];

const ALLOWED_NAMES: &[&str] = &[
    ".gitignore",
    ".gitattributes",
    ".editorconfig",
    ".mudskipper-root",
    "pre-commit",
    "CODEOWNERS",
    "LICENSE",
    "LICENSE-MIT",
    "LICENSE-APACHE",
    ".cmac-root",
    "COPYING",
    "AUTHORS",
];

/// Paths explicitly exempted, with a reason. Keep this empty if at all possible.
const EXCEPTIONS: &[(&str, &str)] = &[
    (
        "apps/mudskipper/bin/bcpack-tables.bin",
        "the BCPack format's constant tables: nothing decodes without them and they cannot be derived (2026-11-23; docs/asset-policy.md)",
    ),
    (
        "apps/mudskipper/bin/fidelityfx-2.4.0/amd_fidelityfx_loader_dx12.dll",
        "AMD's signed FidelityFX SDK 2.4.0 redistributable (MIT), not from the game: the PC upscaler's loader (2026-11-28; docs/asset-policy.md)",
    ),
    (
        "apps/mudskipper/bin/fidelityfx-2.4.0/amd_fidelityfx_upscaler_dx12.dll",
        "AMD's signed FidelityFX SDK 2.4.0 redistributable (MIT), not from the game: FSR 3.1 and 4 (2026-11-28; docs/asset-policy.md)",
    ),
    (
        "apps/mudskipper/bin/fidelityfx-2.4.0/amd_fidelityfx_framegeneration_dx12.dll",
        "AMD's signed FidelityFX SDK 2.4.0 redistributable (MIT), not from the game: FSR frame generation (2026-11-28; docs/asset-policy.md)",
    ),
    (
        "apps/mudskipper/assets/mudskipper.png",
        "Mudskipper's own logo (2026-12-05), drawn in the launcher; not from the game",
    ),
    (
        "apps/mudskipper/assets/mudskipper.ico",
        "the same logo as the executable's and its windows' icon (apps/mudskipper/build.rs); not from the game",
    ),
    // (2026-12-12: the launcher's opening tune.)
    (
        "apps/mudskipper/assets/launcher-theme.mp3",
        "the launcher's opening tune, made for Mudskipper by m3dw1g (2026-12-12), its tag removed; not from the game",
    ),
    (
        "nvidia/cmac/apps/cmac/assets/mudskipper.ico",
        "a copy of the launcher's icon, for the engine's executable (nvidia/cmac/apps/cmac/build.rs); not from the game",
    ),
    (
        "nvidia/cmac/apps/cmac/tests/data/fmad-fixture.compute.dxil",
        "test data: the shader compiler's output for the five-line shader beside it (nvidia/cmac/apps/cmac/build_support/fmad_unmark.rs); not from the game",
    ),
];

const OUR_SOURCE: &str = "engine source of ours in one file, larger than the limit";
/// Said as it is: the size is what this list allows, and it settles nothing
/// about the content (docs/asset-policy.md, "What the check does not decide").
const REPLACED_SHADER: &str = "a replacement shader larger than the limit; its own header says what it was made from";

/// Text files whose type and size are not judged, with a reason. Everything
/// else (binary data, encoded runs, private data) is still checked.
const TEXT_EXCEPTIONS: &[(&str, &str)] = &[
    (
        "nvidia/cmac/crates/lmb-shader/src/emit/join/hdr_join.ll",
        "compiler text of nvidia/cmac/shaders/hdr/join.hlsl, made by nvidia/cmac/tools/build-hdr-join.ps1",
    ),
    ("nvidia/cmac/crates/cmac-gpu/src/draw.rs", OUR_SOURCE),
    ("nvidia/cmac/crates/cmac-gpu/src/host.rs", OUR_SOURCE),
    ("nvidia/cmac/crates/cmac-shader/src/emit/bitcode/opt.rs", OUR_SOURCE),
    ("nvidia/cmac/crates/cmac-shader/src/emit/lower.rs", OUR_SOURCE),
    ("nvidia/cmac/crates/larp-shader/src/emit/bitcode/opt.rs", OUR_SOURCE),
    ("nvidia/cmac/crates/larp-shader/src/emit/lower.rs", OUR_SOURCE),
    ("nvidia/cmac/crates/lmb-shader/src/emit/bitcode/opt.rs", OUR_SOURCE),
    ("nvidia/cmac/crates/lmb-shader/src/emit/lower.rs", OUR_SOURCE),
    ("nvidia/cmac/shaders/replace/1250dc0656b3c091.compute.hlsl", REPLACED_SHADER),
    ("nvidia/cmac/shaders/replace/221925bf9ed4e06e.compute.hlsl", REPLACED_SHADER),
    ("nvidia/cmac/shaders/replace/22f3f0f74693bff9.compute.hlsl", REPLACED_SHADER),
    ("nvidia/cmac/shaders/replace/2561af9577c47289.compute.hlsl", REPLACED_SHADER),
    ("nvidia/cmac/shaders/replace/381ef16494cc782d.compute.hlsl", REPLACED_SHADER),
    ("nvidia/cmac/shaders/replace/43ce3255529b200a.compute.hlsl", REPLACED_SHADER),
    ("nvidia/cmac/shaders/replace/534b3645dd344ab2.compute.hlsl", REPLACED_SHADER),
    ("nvidia/cmac/shaders/replace/693d1d787d4a22eb.compute.hlsl", REPLACED_SHADER),
    ("nvidia/cmac/shaders/replace/6d7fe7745ab9c6d8.compute.hlsl", REPLACED_SHADER),
    ("nvidia/cmac/shaders/replace/7ec122fc9eedf367.compute.hlsl", REPLACED_SHADER),
    ("nvidia/cmac/shaders/replace/813783478ebb80e6.compute.hlsl", REPLACED_SHADER),
    ("nvidia/cmac/shaders/replace/881646f629ed5b13.compute.hlsl", REPLACED_SHADER),
    ("nvidia/cmac/shaders/replace/8e5d070d8d4793ea.compute.hlsl", REPLACED_SHADER),
    ("nvidia/cmac/shaders/replace/9ad3577822ed8af2.compute.hlsl", REPLACED_SHADER),
    ("nvidia/cmac/shaders/replace/a41f0b553a07e79d.compute.hlsl", REPLACED_SHADER),
    ("nvidia/cmac/shaders/replace/a96bb7e19625fc8d.compute.hlsl", REPLACED_SHADER),
    ("nvidia/cmac/shaders/replace/b1e1f8b58b12a8bb.compute.hlsl", REPLACED_SHADER),
    ("nvidia/cmac/shaders/replace/c2d3fdeffa839418.compute.hlsl", REPLACED_SHADER),
    ("nvidia/cmac/shaders/replace/d50c03da6d935d87.compute.hlsl", REPLACED_SHADER),
    ("nvidia/cmac/shaders/replace/e9c39e7efe3c508d.compute.hlsl", REPLACED_SHADER),
    ("nvidia/cmac/shaders/replace/f656e96a62bb116b.compute.hlsl", REPLACED_SHADER),
    ("nvidia/cmac/shaders/replace/fb515ca95d694c18.compute.hlsl", REPLACED_SHADER),
    ("nvidia/cmac/shaders/replace/ffd9788ba9fec033.compute.hlsl", REPLACED_SHADER),
];

const PROGRAM_NAMES: &str = "a list of 64-bit hashes that name programs, not their code";

/// Text files that may hold a long table of `0x` numbers, with a reason.
/// Everything else is still checked.
const TABLES: &[(&str, &str)] = &[
    (
        "nvidia/cmac/apps/cmac/src/hud_virtual.rs",
        "offsets into the executable for one build, a kind docs/asset-policy.md allows",
    ),
    (
        "nvidia/cmac/apps/cmac/src/tree_keys.rs",
        "a list of 64-bit hashes that name trees, for the tree quality setting",
    ),
    ("nvidia/cmac/crates/cmac-gpu/src/lmb081/faster.rs", PROGRAM_NAMES),
    ("nvidia/cmac/crates/cmac-shader/src/emit/bitcode/opt/zero_sign.rs", PROGRAM_NAMES),
    ("nvidia/cmac/crates/larp-shader/tests/title_corpus.rs", PROGRAM_NAMES),
    ("nvidia/cmac/crates/lmb-shader/src/emit/bitcode/opt/hot4k.rs", PROGRAM_NAMES),
    ("nvidia/cmac/crates/lmb-shader/src/emit/by_hash/sound_legacy_muls.rs", PROGRAM_NAMES),
    (
        "nvidia/cmac/third-party/libdeflate-1.27/lib/crc32_tables.h",
        "libdeflate's own CRC-32 tables (MIT), as published",
    ),
    (
        "nvidia/cmac/third-party/opus-1.5.2/celt/entcode.c",
        "Opus's own division table (BSD), as published",
    ),
];

/// Signatures of formats that must never be committed.
const FORBIDDEN_MAGIC: &[(&[u8], &str)] = &[
    (b"MZ", "PE executable"),
    (b"DXBC", "shader container"),
    (b"DDS ", "DDS texture"),
    (b"RIFF", "RIFF (audio/video)"),
    (b"BC\xC0\xDE", "LLVM bitcode"),
    (b"Microsoft C/C++ MSF", "PDB"),
    (b"!<arch>", "library archive"),
    (b"PK\x03\x04", "zip"),
    (b"7z\xBC\xAF", "7-zip"),
    (b"MSCF", "cabinet"),
    (b"\xD0\xCF\x11\xE0", "MSI/OLE"),
];

pub fn run(root: &Path, staged: bool) -> Result<()> {
    let files = list_files(root, staged)?;
    let words = private_data::extra_words(root)?;
    let mut violations = Vec::new();
    for path in &files {
        let content = if staged {
            let out = Command::new("git")
                .args(["show", &format!(":{path}")])
                .current_dir(root)
                .output()?;
            if !out.status.success() {
                continue; // deleted in the index
            }
            out.stdout
        } else {
            match std::fs::read(root.join(path)) {
                Ok(c) => c,
                Err(_) => continue,
            }
        };
        if !EXCEPTIONS.iter().any(|(p, _)| p == path) {
            for problem in check(path, &content) {
                violations.push(format!("{path}: {problem}"));
            }
        }
        for finding in private_data::check(path, &content, words.as_deref().unwrap_or_default()) {
            violations.push(format!("{path}:{finding}"));
        }
    }
    match &words {
        Some(words) => println!("extra word list: {} words checked", words.len()),
        None => println!(
            "extra word list: NOT checked, {} is not set (docs/asset-policy.md)",
            private_data::WORDS_VAR
        ),
    }
    if violations.is_empty() {
        println!("asset policy: {} files ok", files.len());
        return Ok(());
    }
    for v in &violations {
        eprintln!("POLICY: {v}");
    }
    bail!(
        "{} policy violation(s). Nothing from the game and no private data may be \
         committed; see docs/asset-policy.md",
        violations.len()
    )
}

pub(crate) fn list_files(root: &Path, staged: bool) -> Result<Vec<String>> {
    let git = |args: &[&str]| -> Result<Option<Vec<String>>> {
        let out = Command::new("git")
            .args(args)
            .current_dir(root)
            .output()
            .context("running git")?;
        if !out.status.success() {
            return Ok(None);
        }
        Ok(Some(
            out.stdout
                .split(|&b| b == 0)
                .filter(|s| !s.is_empty())
                .map(|s| String::from_utf8_lossy(s).replace('\\', "/"))
                .collect(),
        ))
    };
    if staged {
        return git(&[
            "diff",
            "--cached",
            "--name-only",
            "--diff-filter=ACMR",
            "-z",
        ])?
        .context("--staged needs a git repository");
    }
    if let Some(mut tracked) = git(&[
        "ls-files",
        "-z",
        "--cached",
        "--others",
        "--exclude-standard",
    ])? {
        tracked.sort();
        tracked.dedup();
        return Ok(tracked);
    }
    // Not a git repository: walk everything except build output.
    Ok(walkdir::WalkDir::new(root)
        .into_iter()
        .filter_entry(|e| !matches!(e.file_name().to_str(), Some("target" | ".git")))
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_file())
        .filter_map(|e| {
            e.path()
                .strip_prefix(root)
                .ok()
                .map(|p| p.to_string_lossy().replace('\\', "/"))
        })
        .collect())
}

/// All problems with one file. Pure, for testing.
pub fn check(path: &str, content: &[u8]) -> Vec<String> {
    let mut problems = Vec::new();
    let name = path.rsplit('/').next().unwrap_or(path);
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    let listed = TEXT_EXCEPTIONS.iter().any(|(p, _)| *p == path);
    let allowed = ALLOWED_NAMES.contains(&name)
        || ext.as_deref().is_some_and(|e| {
            ALLOWED_EXTENSIONS.contains(&e)
                || (path.starts_with(ENGINE) && ENGINE_EXTENSIONS.contains(&e))
        });
    if !allowed && !listed {
        problems.push("file type not on the allowlist".to_owned());
    }
    if content.len() > MAX_FILE_SIZE && !listed {
        problems.push(format!(
            "{} bytes exceeds the {MAX_FILE_SIZE}-byte limit",
            content.len()
        ));
    }
    for (magic, what) in FORBIDDEN_MAGIC {
        if content.starts_with(magic) {
            problems.push(format!("looks like a {what}"));
        }
    }
    if content.contains(&0) {
        problems.push("binary content (NUL bytes)".to_owned());
    } else if let Some(run) = longest_encoded_run(content)
        && run > MAX_ENCODED_RUN
    {
        problems.push(format!("{run}-character hex/base64 run (embedded data?)"));
    } else if !TABLES.iter().any(|(p, _)| *p == path) {
        let digits = longest_hex_literal_run(content);
        if digits > MAX_ENCODED_RUN {
            problems.push(format!(
                "{digits} hex digits in one run of \\x/0x literals (embedded data?)"
            ));
        }
    }
    problems
}

/// Longest run of characters that could be hex or base64 payload.
fn longest_encoded_run(content: &[u8]) -> Option<usize> {
    let is_payload = |b: &u8| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=');
    content.split(|b| !is_payload(b)).map(<[u8]>::len).max()
}

/// Most hex digits in `\xNN` escapes or `0x` literals with only commas,
/// whitespace or backslashes between them: a byte string or `xxd -i` array,
/// which `longest_encoded_run` sees as many 3- or 4-character runs.
/// shortcut: decimal arrays (`[77, 90, ...]`) still pass, add a literal count if one shows up.
fn longest_hex_literal_run(content: &[u8]) -> usize {
    let (mut i, mut run, mut longest) = (0, 0, 0);
    while i < content.len() {
        match &content[i..] {
            [b'\\' | b'0', b'x' | b'X', rest @ ..] => {
                let len = rest
                    .iter()
                    .take_while(|b| b.is_ascii_hexdigit() || **b == b'_')
                    .count();
                run += rest[..len].iter().filter(|b| b.is_ascii_hexdigit()).count();
                longest = longest.max(run);
                // Skip a type suffix such as `u8` or `u32`.
                let suffix = rest[len..]
                    .iter()
                    .take_while(|b| b.is_ascii_alphanumeric())
                    .count();
                i += 2 + len + suffix;
            }
            [b, ..] if matches!(b, b',' | b'\\') || b.is_ascii_whitespace() => i += 1,
            _ => {
                run = 0;
                i += 1;
            }
        }
    }
    longest
}

#[cfg(test)]
mod tests {
    use super::check;

    /// Enforces the policy wherever tests run, even in clones without the hook.
    #[test]
    fn repository_passes_policy() {
        super::run(&crate::workspace_root(), false).unwrap();
    }

    #[test]
    fn accepts_source() {
        assert!(check("crates/x/src/lib.rs", b"fn main() {}\n").is_empty());
        assert!(check(".gitignore", b"/target/\n").is_empty());
        assert!(check("tools/.githooks/pre-commit", b"#!/bin/sh\n").is_empty());
        assert!(check(".github/CODEOWNERS", b"* @notcmac\n").is_empty());
        assert!(check(".github/CONTRIBUTING.md", b"# Contributing\n").is_empty());
        assert!(check(
            ".github/pull_request_template.md",
            b"## Summary\n"
        )
        .is_empty());
    }

    #[test]
    fn rejects_game_like_files() {
        assert!(!check("assets/tex.dds", b"DDS \x7c\0\0\0").is_empty());
        assert!(
            !check("notes.txt", b"MZ\x90\0").is_empty(),
            "magic wins over extension"
        );
        assert!(
            !check("data.bin", b"hello").is_empty(),
            "extension not allowed"
        );
        assert!(
            !check("a.rs", &vec![b'a'; 600 * 1024]).is_empty(),
            "too big"
        );
    }

    #[test]
    fn the_engine_folder_is_checked_too() {
        for path in ["a.png", "a.dds", "a.exe", "a.zip", "a.bin", "a.dxil", "a.ico"] {
            assert!(!check(&format!("nvidia/cmac/{path}"), b"x").is_empty(), "{path}");
        }
        assert!(!check("nvidia/cmac/a.py", b"MZ\x90\0").is_empty());
        assert!(!check("nvidia/cmac/a.hlsl", &vec![b' '; 700 * 1024]).is_empty());
        assert!(check("nvidia/cmac/a.c", b"int a;\n").is_empty());
        assert!(!check("apps/a.c", b"int a;\n").is_empty(), "the engine's types stay there");
        let files = super::list_files(&crate::workspace_root(), false).unwrap();
        assert!(files.iter().any(|p| p == "nvidia/cmac/Cargo.toml"));
    }

    #[test]
    fn a_listed_text_file_may_be_large_but_not_hold_data() {
        let (path, _) = super::TEXT_EXCEPTIONS[1];
        assert!(check(path, &vec![b' '; 700 * 1024]).is_empty());
        assert!(!check(path, &vec![b'a'; 700 * 1024]).is_empty());
        assert!(!check(path, b"a\0b").is_empty());
    }

    #[test]
    fn every_exception_is_a_file_with_a_reason() {
        let root = crate::workspace_root();
        let lists = [super::EXCEPTIONS, super::TEXT_EXCEPTIONS, super::TABLES];
        for (path, reason) in lists.into_iter().flatten() {
            assert!(root.join(path).is_file(), "{path} is gone: take it off the list");
            assert!(!reason.is_empty(), "{path}");
        }
    }

    #[test]
    fn rejects_data_smuggled_into_text() {
        let blob = format!("const DATA: &str = \"{}\";", "A1".repeat(400));
        assert!(!check("src/blob.rs", blob.as_bytes()).is_empty());
    }

    /// Synthetic bytes, never game data.
    fn synthetic(n: u32) -> impl Iterator<Item = u32> {
        (0..n).map(|i| (i * 37 + 11) % 256)
    }

    #[test]
    fn rejects_data_smuggled_as_an_escaped_byte_string() {
        // 4096 bytes as one unbroken `\xNN` hex run, the shape a byte-string
        // literal of copied data takes.
        let esc: String = synthetic(4096).map(|b| format!("\\x{b:02x}")).collect();
        let src = format!("pub const DATA: &[u8] = b\"{esc}\";\n");
        assert!(
            !check("src/data.rs", src.as_bytes()).is_empty(),
            "{} bytes of \\x-escaped hex passed",
            src.len()
        );
    }

    #[test]
    fn rejects_data_smuggled_as_a_hex_byte_array() {
        // `xxd -i` style: 4096 bytes as hex literals.
        let lits: Vec<String> = synthetic(4096).map(|b| format!("0x{b:02x}")).collect();
        let src = format!("pub const DATA: [u8; 4096] = [{}];\n", lits.join(", "));
        assert!(
            !check("src/data.rs", src.as_bytes()).is_empty(),
            "{} bytes of hex array passed",
            src.len()
        );
        // A short constant table, like the 16-entry ones in the tree, stays legal.
        let table: Vec<String> = synthetic(16).map(|w| format!("0x{w:08x}_u32")).collect();
        let src = format!(
            "const T: [u32; 16] = [\n    {},\n];\n",
            table.join(",\n    ")
        );
        assert!(check("src/table.rs", src.as_bytes()).is_empty());
    }
}
