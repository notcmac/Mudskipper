//! The first-run setup's look at the game (2026-12-22): whether the program
//! chosen is the whole game, and whether it is the version the engines are
//! made for.
//!
//! The version is read from the program itself: the two numbers in its
//! header that a build has to itself (when it was linked, and how large it
//! is in memory). They are the ones the NVIDIA engine goes by
//! (`nvidia/cmac/crates/cmac-ultrawide/src/patches.rs`, `BUILDS`); that the
//! first run is where to tell a player of another version is from vodka's
//! first run (skuza-oss/vodka v0.9.0, GPL-3.0-or-later,
//! `launcher/src-tauri/src/first_run.rs`, `image_version`). The code here is
//! our own. Where they are other numbers, the version the package's manifest
//! names is said instead. Nothing is refused for its version.

use std::io::Read as _;
use std::path::Path;

/// The build the engines are made for: linked at, size in memory, and the
/// version its package has.
pub(super) const MADE_FOR: (u32, u32, &str) = (0x6af7_83d4, 0x0b06_d000, "1.0.2.1");

/// What stands at the place chosen for the game.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Place {
    /// Nothing chosen, or nothing there.
    #[default]
    None,
    /// The whole game (`launcher::whole`).
    Whole,
    /// A program with no package beside it that names it.
    Alone,
}

/// Which build of the game it is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) enum Build {
    /// The one the engines are made for.
    MadeFor,
    /// Another one; its version where its package names one.
    Other(Option<String>),
    /// The program could not be read.
    #[default]
    Unknown,
}

/// A folder picked for the game that does not hold it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Refused {
    /// A PC game's folder.
    PcGame(String),
    /// No game in it that the launcher can tell.
    Nothing(String),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Look {
    /// The program looked at.
    pub(super) exe: String,
    pub(super) place: Place,
    pub(super) build: Build,
    pub(super) refused: Option<Refused>,
}

/// When a program was linked and its size in memory, from the start of its
/// file; `None` where it is no Windows program.
fn image(head: &[u8]) -> Option<(u32, u32)> {
    let word = |at: usize| Some(u32::from_le_bytes(head.get(at..at + 4)?.try_into().ok()?));
    if head.get(..2)? != b"MZ" {
        return None;
    }
    let pe = word(0x3c)? as usize;
    if head.get(pe..pe.checked_add(4)?)? != b"PE\0\0" {
        return None;
    }
    Some((word(pe + 8)?, word(pe + 0x50)?))
}

/// The package's version in its manifest (`<Identity ... Version="...">`);
/// what is commented out does not count.
fn version_in(manifest: &str) -> Option<String> {
    let mut plain = String::with_capacity(manifest.len());
    let mut rest = manifest;
    while let Some((before, after)) = rest.split_once("<!--") {
        plain.push_str(before);
        rest = after.split_once("-->").map_or("", |(_, after)| after);
    }
    plain.push_str(rest);
    let after = &plain[plain.find("<Identity")? + "<Identity".len()..];
    let tag = after.starts_with(char::is_whitespace).then(|| after.split('>').next()).flatten()?;
    let version = super::super::super::attribute(tag, "Version")?.trim();
    // (Shown to the player: a version, not whatever stands there.)
    (!version.is_empty() && version.len() <= 32 && version.chars().all(|c| c.is_ascii_digit() || c == '.')).then(|| version.to_owned())
}

fn build_of(image: Option<(u32, u32)>, manifest: Option<&str>) -> Build {
    match image {
        Some((linked, size)) if (linked, size) == (MADE_FOR.0, MADE_FOR.1) => Build::MadeFor,
        Some(_) => Build::Other(manifest.and_then(version_in)),
        None => Build::Unknown,
    }
}

/// Looks at the program `exe`: a few kilobytes of it and the manifest beside
/// it, both only read.
pub(super) fn look(exe: &str) -> Look {
    let path = Path::new(exe);
    if exe.is_empty() || !path.is_file() {
        return Look { exe: exe.to_owned(), ..Look::default() };
    }
    let mut head = Vec::new();
    let _ = std::fs::File::open(path).and_then(|f| f.take(64 << 10).read_to_end(&mut head));
    let manifest = path.parent().and_then(|dir| std::fs::read(dir.join("MicrosoftGame.config")).ok()).map(|bytes| super::super::super::manifest_text(&bytes));
    Look {
        exe: exe.to_owned(),
        place: if super::super::whole(path) { Place::Whole } else { Place::Alone },
        build: build_of(image(&head), manifest.as_deref()),
        refused: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The start of a program linked at `linked`, `size` large in memory.
    fn program(linked: u32, size: u32) -> Vec<u8> {
        let mut out = vec![0u8; 0x200];
        out[..2].copy_from_slice(b"MZ");
        out[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        out[0x80..0x84].copy_from_slice(b"PE\0\0");
        out[0x88..0x8c].copy_from_slice(&linked.to_le_bytes());
        out[0xd0..0xd4].copy_from_slice(&size.to_le_bytes());
        out
    }

    #[test]
    fn the_build_is_told_by_the_program_itself() {
        assert_eq!(image(&program(1, 2)), Some((1, 2)));
        for broken in [&b""[..], b"MZ", b"PE\0\0", &program(1, 2)[..0x84], &program(1, 2)[2..]] {
            assert_eq!(image(broken), None);
        }
        // (A header that points past the end, or as far as a number goes.)
        let mut far = program(1, 2);
        far[0x3c..0x40].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(image(&far), None);

        let made_for = image(&program(MADE_FOR.0, MADE_FOR.1));
        assert_eq!(build_of(made_for, None), Build::MadeFor);
        // The program's own numbers decide, whatever its package says.
        assert_eq!(build_of(made_for, Some(r#"<Identity Version="9.9"/>"#)), Build::MadeFor);
        let other = image(&program(MADE_FOR.0, MADE_FOR.1 + 0x1000));
        assert_eq!(build_of(other, Some(r#"<Game><Identity Name="A" Version="1.0.9.0" /></Game>"#)), Build::Other(Some("1.0.9.0".into())));
        assert_eq!(build_of(other, None), Build::Other(None));
        assert_eq!(build_of(None, None), Build::Unknown);
    }

    #[test]
    fn the_version_is_the_packages_own() {
        assert_eq!(version_in(r#"<!-- <Identity Version="1.1"/> --><Identity Name="x" Version='2.0.0.1' Publisher="y"/>"#).as_deref(), Some("2.0.0.1"));
        assert_eq!(version_in(r#"<IdentityList Version="1.1"/>"#), None);
        assert_eq!(version_in(r#"<Identity Name="x"/><Other Version="1.1"/>"#), None);
        assert_eq!(version_in(r#"<Identity Version="&lt;b&gt;"/>"#), None);
        assert_eq!(version_in("<!-- <Identity Version=\"1.1\""), None);
    }

    /// The engine's own table names the same build.
    #[test]
    fn the_engine_is_made_for_the_same_build() {
        let engine = include_str!("../../../../../../nvidia/cmac/crates/cmac-ultrawide/src/patches.rs");
        // (In quotes: its table, not a comment that names the version.)
        let line = engine.lines().find(|l| l.contains(&format!("\"{}\"", MADE_FOR.2))).expect("the engine's builds");
        let line = line.to_ascii_lowercase().replace('_', "");
        assert!(line.contains(&format!("{:#x}", MADE_FOR.0)) && line.contains(&format!("{:#x}", MADE_FOR.1)), "{line}");
    }

    /// What is there is told apart: nothing, a program alone, a whole game.
    #[test]
    fn the_place_is_told_apart() {
        let dir = std::env::temp_dir().join(format!("mudskipper-setup-game-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("title.exe");
        let name = exe.to_string_lossy().into_owned();
        assert_eq!(look("").place, Place::None);
        assert_eq!(look(&name).place, Place::None);
        std::fs::write(&exe, program(MADE_FOR.0, MADE_FOR.1)).unwrap();
        assert_eq!((look(&name).place, look(&name).build), (Place::Alone, Build::MadeFor));
        std::fs::write(dir.join("MicrosoftGame.config"), r#"<Game><Identity Version="1.0.9.0"/><ExecutableList><Executable Name="title.exe" TargetDeviceFamily="Scarlett"/></ExecutableList></Game>"#).unwrap();
        assert_eq!(look(&name).place, Place::Whole);
        std::fs::write(&exe, program(7, 8)).unwrap();
        assert_eq!(look(&name).build, Build::Other(Some("1.0.9.0".into())));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
