//! What stands between a player and a game that runs, in plain words with
//! its fix: found before play ([`before_play`], choices this card cannot
//! carry, each with the choice that fixes it), and after a run that ended
//! badly ([`explain`], what its output says went wrong). Friends who are
//! given only `mudskipper.exe` read these, not the logs (an RTX 4060 at 4K
//! played at 3 frames a second, an RX 9070 XT started a lone copy of the
//! game's executable: 2026-12-06).

use super::choices::{Choices, GRAPHICS, OUTPUTS};

/// One thing found: a short name (to tell the same findings apart), what
/// is wrong and how to fix it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Finding {
    pub key: &'static str,
    pub issue: String,
    pub fix: String,
}

/// A card under this much memory is one of 10 GB or less: the 8 GB class
/// (as `mudskipper_gpu::fit`'s small card).
const SMALL_CARD: u64 = 10_752 << 20;
/// The graphics preset above the console's ([`GRAPHICS`]).
const HIGH: usize = 3;
/// The lowest graphics preset.
const LOW: usize = 0;
/// The 1080p output ([`OUTPUTS`]).
const OUTPUT_1080P: usize = 1;

/// The output's height in lines for an index of [`OUTPUTS`] (the game's
/// own: 4K).
fn height(output: usize) -> u32 {
    OUTPUTS
        .get(output)
        .and_then(|(size, _)| size.split_once('x'))
        .and_then(|(_, h)| h.parse().ok())
        .unwrap_or(2160)
}

/// The card the game runs on, as the launcher found it: PCI vendor, name
/// and own memory in bytes (`mudskipper_gpu::maker::pc`).
pub(super) type Card<'a> = Option<(u32, &'a str, u64)>;

/// Whether a card can run the game at all: DirectX 12 Ultimate (ray tracing
/// hardware, mesh shaders, shader model 6.6). NVIDIA's GTX cards and Intel's
/// own processor graphics cannot (larp's guide: "not supported"); an AMD
/// card is Mudskipper's to judge, which says so in its run.
fn able(vendor: u32, name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    match vendor {
        0x10de => upper.contains("RTX"),
        0x8086 => upper.contains("ARC"),
        _ => true,
    }
}

/// Before play: the choices `c` that will not run on `card`, and `c` with
/// every fix applied. The choices are the player's own: they are told, and
/// the launcher applies the fixes only when asked to. A card the game
/// cannot run on has no fix the launcher can make: that one only tells.
/// (Files missing from the game's folder are told after the run, from what
/// the run says: [`explain`]. No game file is named here: 2026-12-06.)
pub(super) fn before_play(c: &Choices, card: Card) -> (Vec<Finding>, Choices) {
    let mut found = Vec::new();
    let mut fixed = c.clone();
    match card {
        None => found.push(Finding {
            key: "no_card",
            issue: "No graphics card was found: Windows is using its basic display driver.".to_owned(),
            fix: "Install the graphics card's driver from NVIDIA, AMD or Intel, restart the PC, then start the game.".to_owned(),
        }),
        Some((vendor, name, _)) if !able(vendor, name) => found.push(Finding {
            key: "card",
            issue: format!(
                "{name} cannot run the game: it needs a DirectX 12 Ultimate card (ray tracing hardware and mesh shaders)."
            ),
            fix: "A DirectX 12 Ultimate card: NVIDIA RTX 20 series or newer, AMD RX 6000 or newer, or Intel Arc. \
                  On a laptop, plug it in and make sure the game uses the graphics card, not the processor's own graphics."
                .to_owned(),
        }),
        _ => {}
    }
    if let Some(memory) = card.map(|(_, _, m)| m).filter(|&m| m < SMALL_CARD) {
        let gb = mudskipper_hle::maker::gigabytes(memory);
        let lines = height(c.output_in_effect());
        if lines > 1080 && !c.series_s {
            found.push(Finding {
                key: "output",
                issue: format!(
                    "Output {} on a {gb} GB graphics card. At more than 1080p the game needs more of the card's memory than \
                     Windows gives it (about 5 GB on an 8 GB card); the rest spills into the PC's memory and the game runs \
                     at a few frames a second.",
                    if lines >= 2160 { "4K".to_owned() } else { format!("{lines}p") }
                ),
                fix: "Output 1920 \u{d7} 1080".to_owned(),
            });
            fixed.output = OUTPUT_1080P;
        }
        if c.graphics == HIGH {
            found.push(Finding {
                key: "graphics",
                issue: format!("Graphics High on a {gb} GB graphics card: its shadows and detail need more card memory than it has."),
                fix: format!("Graphics {}", GRAPHICS[LOW].1),
            });
            fixed.graphics = LOW;
        }
        if c.ray_tracing {
            found.push(Finding {
                key: "ray_tracing",
                issue: format!("Ray tracing on a {gb} GB graphics card: it needs more card memory than it has."),
                fix: "Ray tracing off".to_owned(),
            });
            fixed.ray_tracing = false;
        }
    }
    let mut kept = Vec::new();
    for part in c.extra.split([';', '\n']).map(str::trim).filter(|p| !p.is_empty()) {
        let named = part.split_once('=').map(|(k, _)| k.trim()).filter(|k| {
            mudskipper_core::names::setting(k).is_some() || k.to_ascii_uppercase().starts_with("LARP_")
        });
        if named.is_some() {
            kept.push(part);
        } else {
            found.push(Finding {
                key: "extra",
                issue: format!("\"{part}\" in Extra settings does nothing: settings there are NAME=value, with a MUD_ or LARP_ name."),
                fix: format!("\"{part}\" taken out of Extra settings"),
            });
        }
    }
    fixed.extra = kept.join("; ");
    (found, fixed)
}

/// The keys of `found`, in a line: what the player has been asked about.
pub(super) fn keys(found: &[Finding]) -> String {
    found.iter().map(|f| f.key).collect::<Vec<_>>().join(",")
}

/// The game's own stops (`int3`, exception `0x80000003`) by their place in
/// its executable, what each means and its fix: larp's troubleshooting guide
/// (`nvidia/larp/docs/troubleshooting-and-crashes.md`, section 3), the same
/// executable under either engine. Added 2026-12-06 so that a failed run
/// says why; told without naming any of the game's files (the repo names
/// none).
const STOPS: [(&[&str], &str, &str, &str); 6] = [
    (
        &["+0x3e42541"],
        "files",
        "The game stopped entering the world: one of its data files is missing from the game's folder (some downloads \
         leave one out).",
        "Copy the whole game again, or let your download tool check and repair the game's files.",
    ),
    (
        &["+0x247af2d"],
        "output",
        "The game stopped at its start over the output size.",
        "Set Output to Game default and pick the upscaler profile (Quality, Balanced, Performance) for the render size instead.",
    ),
    (
        &["+0x2237178", "+0x2237320"],
        "package",
        "The game could not open its own archives: one is missing, renamed (a \" (1)\" added by a download) or not in the \
         same folder as the game's executable.",
        "Keep the game's executable in the same folder as all of the game's other files, with their own names.",
    ),
    (
        &["+0x1ce6e13", "+0x29defb1"],
        "damaged",
        "The game's archives are damaged (a file cut short or zero-filled, often from a paused download).",
        "Let your download tool check and repair the game's files (a \"force recheck\"), or copy the game again.",
    ),
    (
        &["+0x4dcbc9d"],
        "audio",
        "The game could not set up the sound device.",
        "Settings > System > Sound > your output device > Spatial sound: choose Windows Sonic for Headphones once \
         (you can turn it off again), then start the game.",
    ),
    (
        &["+0x2215c35", "+0x23cf683"],
        "watchdog",
        "The game stood still for 30 seconds (most often building shaders the first time) and its own watchdog stopped it.",
        "Start it again: what was built is kept, and it goes on from there.",
    ),
];

/// What a run's output `text` (the end of `launcher-output.txt`) and its
/// exit `code` (where known) say went wrong, and how to fix it; `None`
/// where nothing known is in them.
pub(super) fn explain(text: &str, code: Option<u32>) -> Option<Finding> {
    let has = |needle: &str| text.contains(needle);
    let lower = text.to_ascii_lowercase();
    let stopped = has("unhandled exception 0x80000003") || code == Some(0x8000_0003);
    if stopped
        && let Some((_, key, issue, fix)) = STOPS.iter().find(|(at, ..)| at.iter().any(|a| has(a)))
    {
        return Some(Finding { key, issue: (*issue).to_owned(), fix: (*fix).to_owned() });
    }
    // larp's own stop when a texture of the water has no copy on the card:
    // the game ran on a processor's own graphics, or an 8 GB card was full.
    if has("WaterTarget") || code == Some(0xC000_0409) {
        return Some(Finding {
            key: "igpu",
            issue: "The game ran on the processor's own graphics instead of the graphics card, or the card ran out of memory."
                .to_owned(),
            fix: "Start it again: the launcher now tells Windows to use the graphics card for it. On a card of 8 GB, \
                  choose Output 1920 \u{d7} 1080 and close browsers, Discord and OBS."
                .to_owned(),
        });
    }
    if has("the title's own DLLs are missing") {
        return Some(Finding {
            key: "folder",
            // Told without naming the DLLs: the run's own line names them
            // (no game file is named in the repository, 2026-12-06).
            issue: "The game's folder is not the whole game: DLLs the game's executable needs are not beside it."
                .to_owned(),
            fix: "Extract the whole game into one folder, put mudskipper.exe in it and start it from there (or choose \
                  the game's executable in that folder under Game & Tools)."
                .to_owned(),
        });
    }
    // The game stops itself when its own fixed memory pool is full: the
    // graphics levels above the console's on an RX 7900 XTX and an RTX 5070
    // Ti alike (2026-12-06); on a Series S also at its native size without
    // an upscaler (larp's guide).
    if stopped && has("+0x2219650") {
        return Some(Finding {
            key: "game_memory",
            issue: "The game stopped itself: its own memory pool was full (graphics levels above the console's do that)."
                .to_owned(),
            fix: "Choose Graphics: Console (Series X) or Medium. As a Series S, pick an upscaler profile (Quality or \
                  Performance) rather than the game's full size."
                .to_owned(),
        });
    }
    if has("DXGI_ERROR_DEVICE_REMOVED")
        || has("DXGI_ERROR_DEVICE_HUNG")
        || has("0x887A0005")
        || has("0x887A0006")
        || lower.contains("device removed")
        || lower.contains("device was removed")
        || matches!(code, Some(0x887A_0005 | 0x887A_0006))
    {
        return Some(Finding {
            key: "driver",
            issue: "The graphics driver stopped the game: the card hung or ran out of memory.".to_owned(),
            fix: "On NVIDIA, say Yes when the launcher offers to raise the driver's shader heap (it asks at the next \
                  start). Update the graphics driver, then lower Output and Graphics and turn frame generation off. \
                  Close programs that use the card (browsers, Discord, OBS)."
                .to_owned(),
        });
    }
    if has("0x800705AF") || lower.contains("commitment limit") || lower.contains("paging file is too small") {
        return Some(Finding {
            key: "page_file",
            issue: "Windows ran out of memory for the game (its page file is too small).".to_owned(),
            fix: "Let Windows manage the page file size, or set it to 64 GB or more: Settings > System > About > \
                  Advanced system settings > Performance Settings > Advanced > Virtual memory. Then restart the PC."
                .to_owned(),
        });
    }
    if lower.contains("could not be started") || lower.contains("access is denied") {
        return Some(Finding {
            key: "blocked",
            issue: "Windows or an antivirus stopped the game from starting.".to_owned(),
            fix: "Allow mudskipper.exe in your antivirus (or add the game's folder as an exclusion), then start it again."
                .to_owned(),
        });
    }
    if lower.contains("larp's files built into this program could not be unpacked") {
        return Some(Finding {
            key: "unpack",
            issue: "The NVIDIA engine could not be unpacked into %LOCALAPPDATA%\\mudskipper.".to_owned(),
            fix: "Free some disk space on drive C: (about 100 MB) and start it again.".to_owned(),
        });
    }
    if has("unhandled exception") || has("panicked at") {
        return Some(Finding {
            key: "crash",
            issue: "The game crashed.".to_owned(),
            fix: "Press Defaults (Game & Tools) to put the settings back, update the graphics driver and start it again. \
                  If it crashes again, send %LOCALAPPDATA%\\mudskipper\\logs\\launcher-output.txt."
                .to_owned(),
        });
    }
    None
}

/// The last `bytes` of `path`, as text (what a run wrote last).
pub(super) fn tail(path: &std::path::Path, bytes: u64) -> String {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut file) = std::fs::File::open(path) else {
        return String::new();
    };
    let size = file.metadata().map_or(0, |m| m.len());
    let _ = file.seek(SeekFrom::Start(size.saturating_sub(bytes)));
    let mut out = Vec::new();
    let _ = file.read_to_end(&mut out);
    String::from_utf8_lossy(&out).into_owned()
}

/// `found` as a message: each issue with its fix.
pub(super) fn message(found: &[Finding]) -> String {
    found.iter().map(|f| format!("\u{2022} {}\n    Fix: {}", f.issue, f.fix)).collect::<Vec<_>>().join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    const EIGHT_GB: u64 = 7956 << 20;
    const SIXTEEN_GB: u64 = 16191 << 20;
    /// The RTX 4060 of 2026-12-06 and a 16 GB card.
    const RTX_4060: Card = Some((0x10de, "NVIDIA GeForce RTX 4060", EIGHT_GB));
    const RTX_5070_TI: Card = Some((0x10de, "NVIDIA GeForce RTX 5070 Ti", SIXTEEN_GB));

    #[test]
    fn a_big_card_has_nothing_to_fix() {
        let c = Choices { output: 3, graphics: HIGH, ray_tracing: true, ..Choices::default() };
        let (found, fixed) = before_play(&c, RTX_5070_TI);
        assert!(found.is_empty());
        assert_eq!(fixed, c);
        let amd = Some((0x1002, "AMD Radeon RX 9070 XT", SIXTEEN_GB));
        assert!(before_play(&c, amd).0.is_empty());
    }

    #[test]
    fn an_8_gb_card_at_4k_is_told_and_offered_1080p() {
        // The RTX 4060 of 2026-12-06: 4K output, Quality.
        let c = Choices { output: 3, fsr: 1, ..Choices::default() };
        let (found, fixed) = before_play(&c, RTX_4060);
        assert_eq!(keys(&found), "output");
        assert!(found[0].issue.contains("4K") && found[0].issue.contains("8 GB"), "{}", found[0].issue);
        assert_eq!(fixed.output, OUTPUT_1080P);
        // High graphics and ray tracing too.
        let c = Choices { output: 1, graphics: HIGH, ray_tracing: true, ..Choices::default() };
        let (found, fixed) = before_play(&c, RTX_4060);
        assert_eq!(keys(&found), "graphics,ray_tracing");
        assert_eq!((fixed.graphics, fixed.ray_tracing), (LOW, false));
        // Fine at 1080p, and on a Series S (its own lower size).
        assert!(before_play(&Choices { output: 1, ..Choices::default() }, RTX_4060).0.is_empty());
        assert!(before_play(&Choices { output: 3, series_s: true, ..Choices::default() }, RTX_4060).0.is_empty());
    }

    #[test]
    fn a_card_the_game_cannot_run_on_is_told_with_nothing_to_fix() {
        let c = Choices { output: 1, ..Choices::default() };
        for card in [
            Some((0x10de, "NVIDIA GeForce GTX 1080 Ti", 11 << 30)),
            Some((0x8086, "Intel(R) UHD Graphics 770", 1 << 30)),
        ] {
            let (found, fixed) = before_play(&c, card);
            assert_eq!(found[0].key, "card", "{card:?}");
            assert_eq!(fixed, c, "nothing the launcher can change");
        }
        assert_eq!(before_play(&c, None).0[0].key, "no_card");
        assert!(before_play(&c, Some((0x8086, "Intel(R) Arc(TM) A770 Graphics", SIXTEEN_GB))).0.is_empty());
    }

    #[test]
    fn extra_settings_that_do_nothing_are_told_and_taken_out() {
        let c = Choices { extra: "MUD_DLSS=1; nonsense; LARP_RESOLUTION=1920x1080; FOO=1".into(), ..Choices::default() };
        let (found, fixed) = before_play(&c, RTX_5070_TI);
        assert_eq!(keys(&found), "extra,extra");
        assert_eq!(fixed.extra, "MUD_DLSS=1; LARP_RESOLUTION=1920x1080");
    }

    #[test]
    fn the_friends_logs_are_explained() {
        // An RX 9070 XT started from Downloads beside a lone copy of the executable.
        let lone = "Error: the title's own DLLs are missing: a.dll, b.dll, c.dll not in C:\\Users\\x\\Downloads";
        assert_eq!(explain(lone, Some(1)).unwrap().key, "folder");
        // An RX 7900 XTX at Graphics High.
        let full = "Mudskipper: unhandled exception 0x80000003 at mudskipper-image-0123456789abcdef.dll+0x2219650";
        assert_eq!(explain(full, None).unwrap().key, "game_memory");
        assert_eq!(explain("host device: DXGI_ERROR_DEVICE_REMOVED (0x887A0005)", None).unwrap().key, "driver");
        assert_eq!(explain("", Some(0x887A_0005)).unwrap().key, "driver");
        assert_eq!(explain("Mudskipper: unhandled exception 0xc0000005 at x.dll+0x10", None).unwrap().key, "crash");
        assert!(explain("INFO all well", Some(1)).is_none());
    }

    #[test]
    fn larps_known_stops_are_explained() {
        let stop = |at: &str| format!("larp: unhandled exception 0x80000003 at larp-image-0123456789abcdef.dll{at}");
        for (at, key) in [
            ("+0x3e42541", "files"),
            ("+0x247af2d", "output"),
            ("+0x2237320", "package"),
            ("+0x29defb1", "damaged"),
            ("+0x4dcbc9d", "audio"),
            ("+0x23cf683", "watchdog"),
            ("+0x2219650", "game_memory"),
        ] {
            assert_eq!(explain(&stop(at), Some(0x8000_0003)).unwrap().key, key, "{at}");
        }
        assert_eq!(explain("WaterTarget: no host copy of the texture; stopping", None).unwrap().key, "igpu");
        assert_eq!(explain("", Some(0xC000_0409)).unwrap().key, "igpu");
    }

    #[test]
    fn the_tail_of_a_file_is_its_end() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.txt");
        std::fs::write(&path, "first line\nlast line\n").unwrap();
        assert_eq!(tail(&path, 10), "last line\n");
        assert_eq!(tail(&path, 1000), "first line\nlast line\n");
        assert_eq!(tail(&dir.path().join("none"), 10), "");
    }
}
