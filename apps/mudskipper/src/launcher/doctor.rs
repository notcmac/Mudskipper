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
/// The 1440p output ([`OUTPUTS`]; [`ram_output`], Round 5 R5-1.3, 2026-12-07).
const OUTPUT_1440P: usize = 2;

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
        // With the card memory plan's words since 2026-12-06 (an RTX 4060
        // with ray tracing on held 107% of what Windows gave it): what the
        // card gives a game, the 85% aim and what fits (`memory::advice`).
        // Larp's levels are checked against the plan; an AMD card is told
        // as before, ray tracing being on or off there.
        let plan = super::memory::plan(c, memory >> 20, 0);
        if c.ray_tracing && (c.maker.plays_mudskipper() || plan.rt_fits == 0) {
            found.push(Finding {
                key: "ray_tracing",
                issue: format!(
                    "Ray tracing on a {gb} GB graphics card: it needs about 0.8 GB more of the card's memory than it has room \
                     for. {}",
                    super::memory::advice(c, &plan)
                ),
                fix: "Ray tracing off".to_owned(),
            });
            fixed.ray_tracing = false;
            fixed.rt_level = 0;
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

/// The master plan's S3.6 (added 2026-12-06 evening): the page file and the
/// disk before play, not only in the explanation after a run that ran out
/// of either ([`explain`]'s "page_file" and unpack findings). On both
/// engines: NVIDIA's shader compiler keeps 70 to 130 MB of commit for each
/// pipeline it makes fresh, and the caches of shaders, pipelines and the
/// driver grow on the disk of the user's app data while the game plays.
///
/// `ram` is the PC's memory in bytes; `paging` the page files Windows is
/// set to make (`PagingFiles`, one entry a line: `<path> <min MB> <max MB>`,
/// sizes 0 or none for a size Windows manages, `?:\pagefile.sys` for all
/// drives managed), `None` where it could not be read; `free` the free bytes
/// of the drives that matter by their letter. Only told: the launcher
/// cannot change them.
pub(super) fn system(ram: u64, paging: Option<&str>, free: &[(char, u64)]) -> Vec<Finding> {
    const GB: u64 = 1 << 30;
    let mut found = Vec::new();
    let page_fix = "Let Windows manage the page file size, or set it to 64 GB or more: Settings > System > About > \
                    Advanced system settings > Performance Settings > Advanced > Virtual memory."
        .to_owned();
    // (Drives whose page file Windows grows, which needs room there.)
    let mut grows = Vec::new();
    if let Some(paging) = paging {
        let entries: Vec<Vec<&str>> =
            paging.lines().map(|l| l.split_whitespace().collect::<Vec<_>>()).filter(|w| !w.is_empty()).collect();
        let mut set_mb = 0u64;
        for words in &entries {
            let drive = words[0].chars().next().unwrap_or('?').to_ascii_uppercase();
            let max: u64 = words.get(2).and_then(|w| w.parse().ok()).unwrap_or(0);
            if max == 0 {
                grows.push(drive);
            } else {
                set_mb += max;
            }
        }
        if entries.is_empty() {
            found.push(Finding {
                key: "page_file_none",
                issue: "Windows has no page file. The game and its pipeline compiles need more memory than the PC has; \
                        without a page file it stops when the memory runs out."
                    .to_owned(),
                fix: page_fix.clone(),
            });
        } else if grows.is_empty() && ram + (set_mb << 20) < 64 * GB {
            found.push(Finding {
                key: "page_file",
                issue: format!(
                    "The page file is set to at most {} GB, with {} GB of memory: {} GB in all. The game and its pipeline \
                     compiles can need more, and it stops when it runs out.",
                    set_mb >> 10,
                    ram / GB,
                    (ram + (set_mb << 20)) / GB
                ),
                fix: page_fix.clone(),
            });
        }
    }
    let system = std::env::var("SystemDrive").ok().and_then(|d| d.chars().next()).unwrap_or('C').to_ascii_uppercase();
    for &(drive, bytes) in free {
        let page_file_here = grows.iter().any(|&g| g == drive || (g == '?' && drive == system));
        let need = if page_file_here { 24 * GB } else { 16 * GB };
        if bytes < need {
            found.push(Finding {
                // Under 20 GB free Play waits ([`blocking`]; Round 5 R5-1.3,
                // 2026-12-07); above it, as before, only told.
                key: if bytes < BLOCKING_FREE { "disk_full" } else { "disk" },
                issue: format!(
                    "Drive {drive}: has {:.1} GB free. The game's shaders, pipelines and the graphics driver's cache are kept \
                     there{}, and they grow while it plays.",
                    bytes as f64 / GB as f64,
                    if page_file_here { ", and Windows grows its page file there" } else { "" }
                ),
                fix: format!("Free at least {} GB on drive {drive}:.", need / GB),
            });
        }
    }
    found
}

/// Free space under which the page file's and caches' drive stops Play
/// rather than only being told (Round 5 R5-1.3, 2026-12-07: a 16 GB PC with
/// 1.5 GiB of commit left lets go of its caches; a page file that cannot
/// grow stops the game). Checked where the system checks are asked for
/// ([`system_checks`]), as the rest of [`system`].
const BLOCKING_FREE: u64 = 20 << 30;

/// Whether one of `found` stops Play until it is fixed: a drive with less
/// than [`BLOCKING_FREE`] (Round 5 R5-1.3, 2026-12-07). The rest are
/// questions the player may answer "play as set".
pub(super) fn blocking(found: &[Finding]) -> bool {
    found.iter().any(|f| f.key == "disk_full")
}

/// 4K output on a PC of 16 GB of memory or less (Round 5 R5-1.3,
/// 2026-12-07; asked for with the RAM tier, `choices::ram_tier_asked`):
/// told, and `fixed` set to 1440p where it is above it. `ram` is the PC's
/// memory in bytes. A Series S renders at its own lower size: nothing told.
pub(super) fn ram_output(c: &Choices, fixed: &mut Choices, ram: u64) -> Option<Finding> {
    if !super::choices::ram_is_small(ram) || c.series_s || height(c.output_in_effect()) < 2160 {
        return None;
    }
    if height(fixed.output_in_effect()) > 1440 {
        fixed.output = OUTPUT_1440P;
    }
    Some(Finding {
        key: "ram_output",
        issue: format!(
            "Output 4K with {} GB of memory. At 4K the game keeps more in the PC's memory than that leaves it: Windows \
             takes the game's caches back, and textures load again and again (pop-in and flicker).",
            (ram + (1 << 29)) >> 30
        ),
        fix: "Output 2560 \u{d7} 1440".to_owned(),
    })
}

/// [`system`] for this PC (S3.6, 2026-12-06): its memory, the page file
/// setting from the registry, and the free space of the drive of the
/// user's app data (where the caches are). Asked for before play with
/// `MUD_PREPLAY_SYSTEM=1` ([`system_checks`]); the `doctor` command tells
/// them always.
pub(super) fn system_now() -> Vec<Finding> {
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    // SAFETY: a plain structure of numbers, its length set as the call asks.
    let mut m: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    m.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
    // SAFETY: `m` is ours and of the stated length.
    if unsafe { GlobalMemoryStatusEx(&mut m) } == 0 {
        return Vec::new();
    }
    // (The same reading as larp's commit ceiling: one entry a line here.)
    let paging = super::larp::paging_files().map(|s| s.replace('\0', "\n"));
    let drive = super::home().ok().and_then(|h| h.to_string_lossy().chars().next()).map(|d| d.to_ascii_uppercase());
    let free: Vec<(char, u64)> = drive
        .and_then(|d| {
            let root = wide(&format!("{d}:\\"));
            let mut available = 0u64;
            // SAFETY: a NUL-terminated root; Windows fills the one count asked for.
            let ok = unsafe { GetDiskFreeSpaceExW(root.as_ptr(), &mut available, std::ptr::null_mut(), std::ptr::null_mut()) };
            (ok != 0).then_some((d, available))
        })
        .into_iter()
        .collect();
    let mut found = system(m.ullTotalPhys, paging.as_deref(), &free);
    // The memory's speed (the master plan's G3, 2026-12-06): the advisor's
    // check, for both engines here.
    found.extend(ram_speed(crate::advisor::ram_below_rated()));
    found
}

/// The memory running below its rated speed (`crate::advisor`), as a
/// finding: only told, the fix is the firmware's (added 2026-12-06, G3).
pub(super) fn ram_speed(speed: Option<(u16, u16)>) -> Option<Finding> {
    Some(Finding {
        key: "ram_speed",
        issue: crate::advisor::ram_text(speed)?,
        fix: "Turn on XMP (Intel) or EXPO (AMD) in the PC's firmware (BIOS) settings, then start the PC again.".to_owned(),
    })
}

/// Whether Play checks the page file and the disk ([`system_now`]):
/// `MUD_PREPLAY_SYSTEM=1` in Extra settings or the environment, off by
/// default until it has been seen on an AMD and an NVIDIA PC (the parity
/// rule).
pub(super) fn system_checks(c: &Choices) -> bool {
    c.settings(false)
        .get("MUD_PREPLAY_SYSTEM")
        .cloned()
        .or_else(|| std::env::var("MUD_PREPLAY_SYSTEM").ok())
        .is_some_and(|v| v.trim() == "1")
}

/// About what the game needs of the card's own memory at an output of
/// `lines`, on Mudskipper's engine (an AMD card) or larp's: from play logs
/// (an RX 9070 XT at 4K, FSR Performance: 11-12 GB in use; larp keeps less
/// with its streaming budget). Rough, for [`sharing`] only.
fn needs_mb(lines: u32, mudskipper: bool) -> u64 {
    match (lines, mudskipper) {
        (2160.., true) => 12_000,
        (1440.., true) => 10_000,
        (_, true) => 8_500,
        (2160.., false) => 10_000,
        (1440.., false) => 8_000,
        (_, false) => 6_000,
    }
}

/// Other programs holding so much of the card's own memory that the game
/// will not have room (`users`: each program and the bytes it holds,
/// largest first, `mudskipper_gpu::card_users`). Added 2026-12-06: on an
/// RX 9070 XT Discord held 5 GB and its Clips recorder 0.9 GB; 45 s into
/// play Windows cut the game's share of the card from 15.4 to 11.2 GB, its
/// textures stopped loading and the picture went black and broken at 18
/// frames a second. Nothing for the launcher to change: the player is
/// told which programs to close. Told when they hold 3 GB or more, or
/// enough that the card less theirs (and Windows' own ~0.8 GB) is under
/// what the game needs at the chosen output ([`needs_mb`]).
pub(super) fn sharing(c: &Choices, card: Card, users: &[(String, u64)]) -> Option<Finding> {
    const MB: u64 = 1 << 20;
    let (_, name, memory) = card?;
    // Left out: programs Windows will not name (its own protected ones, as
    // the desktop's compositor: about 1 GB on both PCs looked at, nothing a
    // player can close) and the game's own engines (a run still open).
    let ours = |who: &str| ["larp.exe", "mudskipper.exe"].iter().any(|o| who.eq_ignore_ascii_case(o));
    let named: Vec<&(String, u64)> =
        users.iter().filter(|(who, b)| *b >= 256 * MB && !who.starts_with("pid ") && !ours(who)).collect();
    let total: u64 = named.iter().map(|(_, b)| b).sum();
    let left = (memory / MB).saturating_sub(total / MB).saturating_sub(800);
    let need = needs_mb(height(c.output_in_effect()), c.maker.plays_mudskipper());
    // S1.3d (2026-12-06): also against the tier's aim, where asked for.
    let past = sharing_aim(c) && past_the_aim(c, memory / MB, total / MB);
    if !past && (total < 768 * MB || (total < 3072 * MB && left >= need)) {
        return None;
    }
    let gb = |b: u64| format!("{:.1} GB", b as f64 / (1u64 << 30) as f64);
    let list: Vec<String> = named
        .iter()
        .take(4)
        .map(|(who, b)| format!("{who} {}", gb(*b)))
        .collect();
    let discord = named.iter().any(|(who, _)| who.to_ascii_lowercase().starts_with("discord"));
    Some(Finding {
        key: "sharing",
        issue: format!(
            "Other programs are holding {} of the {name}'s {} of memory: {}. Once the game is running Windows gives \
             them their part, the game's textures stop loading (a black, grey or broken picture) and it slows to a crawl.{}",
            gb(total),
            gb(memory),
            list.join(", "),
            if past {
                format!(
                    " With them open, these choices pass the {}% the game should stay under; without them they fit.",
                    super::memory::AIM_PERCENT
                )
            } else {
                String::new()
            }
        ),
        fix: if discord {
            "Close them before playing. Discord: right-click its icon by the clock > Quit Discord (or turn off Clips \
             and the in-game overlay in its settings)."
                .to_owned()
        } else {
            "Close them before playing (browsers, recording, streaming or wallpaper programs).".to_owned()
        },
    })
}

/// The master plan's S1.3d (added 2026-12-06 evening): other programs on
/// the card checked against the tier's aim (`memory::plan`: 85% of what
/// Windows gives the game), not only the rough need of [`needs_mb`]. True
/// where the choices fit the aim with the card to themselves and do not with
/// `others_mb` held: the other programs are what stands in the way.
fn past_the_aim(c: &Choices, card_mb: u64, others_mb: u64) -> bool {
    others_mb > 0 && !super::memory::plan(c, card_mb, others_mb).fits && super::memory::plan(c, card_mb, 0).fits
}

/// Whether [`sharing`] also checks [`past_the_aim`]: `MUD_SHARING_AIM=1` in
/// Extra settings or the environment, off by default until an A/B on an AMD
/// and an NVIDIA PC (the parity rule).
fn sharing_aim(c: &Choices) -> bool {
    c.settings(false)
        .get("MUD_SHARING_AIM")
        .cloned()
        .or_else(|| std::env::var("MUD_SHARING_AIM").ok())
        .is_some_and(|v| v.trim() == "1")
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
// (7 since `memory_check`, G4, 2026-12-06.)
const STOPS: [(&[&str], &str, &str, &str); 7] = [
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
    // The master plan's G4 (2026-12-06): the one stop in the reviewed bug
    // reports the doctor did not know, an RTX 4060 of 8 GB with ray tracing
    // on, 107% of the card's share and 93% of the PC's memory in use when
    // the game stopped at its own check (bug report rtx4060-vram-rt). An
    // offset in the title, so it reads the same from either engine.
    (
        &["+0x2279daa"],
        "memory_check",
        "The game stopped at one of its own checks while the graphics card and the PC were nearly out of memory (the \
         last time: an 8 GB card with ray tracing on, and 93% of the PC's memory in use).",
        "Turn ray tracing off on a card of 8 GB, choose Output 1920 \u{d7} 1080, close browsers, Discord and OBS, and let \
         Windows manage the page file size.",
    ),
    (
        &["+0x2215c35", "+0x23cf683"],
        "watchdog",
        "The game stood still for 30 seconds (most often building shaders the first time) and its own watchdog stopped it.",
        "Start it again: what was built is kept, and it goes on from there.",
    ),
];

/// The fix for a card the driver stopped (`explain`'s "driver"), by the
/// card's maker: the shader-heap advice is NVIDIA's alone (an AMD card's
/// driver has no such setting; the user saw it on an RX 7900 XTX,
/// 2026-12-07), and host ray tracing on AMD is still a test.
fn driver_fix(maker: crate::launcher::choices::Maker) -> &'static str {
    use crate::launcher::choices::Maker;
    match maker {
        Maker::NvidiaRtx => {
            "On NVIDIA, say Yes when the launcher offers to raise the driver's shader heap (it asks at the next \
             start). Update the graphics driver, then lower Output and Graphics and turn frame generation off. \
             Close programs that use the card (browsers, Discord, OBS)."
        }
        Maker::Amd => {
            "If ray tracing was on, start again with it off: hardware ray tracing on AMD cards (MUD_RT_HOST=1) \
             is still being tested. Otherwise update the AMD driver, then lower Output and Graphics and turn \
             frame generation off. Close programs that use the card (browsers, Discord, OBS)."
        }
        Maker::Other => {
            "Update the graphics driver, then lower Output and Graphics and turn frame generation off. Close \
             programs that use the card (browsers, Discord, OBS)."
        }
    }
}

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
            fix: driver_fix(crate::launcher::choices::Maker::of_this_pc()).to_owned(),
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
    fn programs_holding_the_cards_memory_are_named() {
        const MB: u64 = 1 << 20;
        let amd = Some((0x1002, "AMD Radeon RX 9070 XT", SIXTEEN_GB));
        let c = Choices { output: 3, ..Choices::default() };
        // The RX 9070 XT's play log of 2026-12-06: Discord and its Clips.
        let users = vec![
            ("Discord.exe".to_owned(), 5097 * MB),
            ("pid 2268".to_owned(), 1230 * MB),
            ("discord_clips.exe".to_owned(), 907 * MB),
            ("steam.exe".to_owned(), 100 * MB),
        ];
        let f = sharing(&c, amd, &users).expect("told");
        assert_eq!(f.key, "sharing");
        assert!(f.issue.contains("Discord.exe 5.0 GB") && f.issue.contains("discord_clips.exe 0.9 GB"), "{}", f.issue);
        assert!(f.issue.contains("holding 5.9 GB"), "unnamed programs are not counted: {}", f.issue);
        assert!(!f.issue.contains("steam") && !f.issue.contains("pid"), "{}", f.issue);
        // This PC's of 2026-12-06: larp still open, an unnamed 1 GB, Discord
        // 0.7 GB and a wallpaper 0.4 GB: nothing to tell.
        let here = vec![
            ("larp.exe".to_owned(), 1163 * MB),
            ("pid 1460".to_owned(), 1041 * MB),
            ("Discord.exe".to_owned(), 683 * MB),
            ("wallpaper64.exe".to_owned(), 419 * MB),
        ];
        assert_eq!(sharing(&c, RTX_5070_TI, &here), None);
        assert!(f.fix.contains("Quit Discord"), "{}", f.fix);
        // A browser's few hundred MB on a 16 GB card: nothing to tell.
        assert_eq!(sharing(&c, amd, &[("chrome.exe".to_owned(), 600 * MB)]), None);
        assert_eq!(sharing(&c, amd, &[]), None);
        // 3.3 GB is told; 2.2 GB leaves a 16 GB card enough even at 4K.
        let big = [("obs64.exe".to_owned(), 3300 * MB)];
        assert!(sharing(&c, amd, &big).is_some_and(|f| f.fix.contains("recording")));
        let two = [("obs64.exe".to_owned(), 2200 * MB)];
        assert_eq!(sharing(&c, amd, &two), None);
        // On an 8 GB card 2.2 GB leaves larp too little at 1080p.
        let rtx = Choices { output: 1, maker: crate::launcher::choices::Maker::NvidiaRtx, ..Choices::default() };
        assert!(sharing(&rtx, RTX_4060, &two).is_some());
        assert_eq!(sharing(&c, None, &users), None);
    }

    /// S1.3d (2026-12-06): other programs that alone push the choices past
    /// the tier's aim are what is in the way; nothing else is.
    #[test]
    fn other_programs_that_push_the_choices_past_the_aim_are_told() {
        use crate::launcher::choices::Maker;
        // An AMD card of 16 GB at 4K fits the aim with the card to itself
        // (12 GB of 12.1); 1 GB held by others puts it past.
        let amd = Choices { maker: Maker::Amd, output: 3, ray_tracing: false, ..Choices::default() };
        assert!(past_the_aim(&amd, 16_303, 1_024));
        assert!(!past_the_aim(&amd, 16_303, 0), "nothing held");
        // An 8 GB card at 1080p does not fit with nothing held: the others
        // are not what stands in the way (`before_play` tells that one).
        let small = Choices { output: 1, ..amd.clone() };
        assert!(!past_the_aim(&small, 8_176, 1_024));
        // Without the switch the old rule holds: 1 GB of others is not told.
        let users = [("Discord.exe".to_owned(), 1u64 << 30)];
        if !sharing_aim(&amd) {
            assert_eq!(sharing(&amd, Some((0x1002, "AMD Radeon RX 9070 XT", 16_303 << 20)), &users), None);
        }
    }

    /// S3.6 (2026-12-06): the page file and the disk before play.
    #[test]
    fn memory_below_its_rated_speed_is_told() {
        // G3 (2026-12-06): a finding only with a speed found.
        let found = ram_speed(Some((4800, 6000))).expect("told");
        assert_eq!(found.key, "ram_speed");
        assert!(found.issue.contains("4800") && found.fix.contains("EXPO"));
        assert_eq!(ram_speed(None), None);
    }

    #[test]
    fn the_page_file_and_the_disk_are_told_before_play() {
        const GB: u64 = 1 << 30;
        let keys = |found: Vec<Finding>| found.iter().map(|f| f.key).collect::<Vec<_>>();
        // This PC: 32 GB, a 128 GB page file set on C:, room to spare.
        assert!(system(32 * GB, Some("C:\\pagefile.sys 131072 131072"), &[('C', 400 * GB)]).is_empty());
        // Windows managing it (all drives, or one): nothing, with room.
        assert!(system(16 * GB, Some("?:\\pagefile.sys"), &[('C', 100 * GB)]).is_empty());
        assert!(system(16 * GB, Some("C:\\pagefile.sys 0 0"), &[('C', 100 * GB)]).is_empty());
        // None at all, or set small.
        assert_eq!(keys(system(32 * GB, Some(""), &[])), ["page_file_none"]);
        let small = system(16 * GB, Some("C:\\pagefile.sys 4096 16384"), &[]);
        assert_eq!(keys(small.clone()), ["page_file"]);
        assert!(small[0].issue.contains("at most 16 GB, with 16 GB of memory: 32 GB in all"), "{}", small[0].issue);
        // Unreadable: nothing said of it.
        assert!(system(16 * GB, None, &[]).is_empty());
        // The disk: 16 GB for the caches, 24 where Windows grows its page file.
        // Under 20 GB free Play waits (Round 5 R5-1.3, 2026-12-07).
        let full = system(32 * GB, Some("D:\\pagefile.sys 65536 65536"), &[('C', 10 * GB)]);
        assert_eq!(keys(full.clone()), ["disk_full"]);
        assert!(blocking(&full));
        assert!(system(32 * GB, Some("D:\\pagefile.sys 65536 65536"), &[('C', 20 * GB)]).is_empty());
        let grows = system(32 * GB, Some("C:\\pagefile.sys 0 0"), &[('C', 20 * GB)]);
        assert_eq!(keys(grows.clone()), ["disk"]);
        assert!(!blocking(&grows), "20 GB free: told, not waited on");
        assert!(grows[0].fix.contains("24 GB on drive C:"), "{}", grows[0].fix);
        assert!(blocking(&system(32 * GB, Some("C:\\pagefile.sys 0 0"), &[('C', 19 * GB)])));
    }

    /// Round 5 R5-1.3 (2026-12-07): 4K on 16 GB of memory is told and
    /// offered 1440p; 32 GB, 1440p or a Series S: nothing.
    #[test]
    fn four_k_on_16_gb_of_memory_is_told_and_offered_1440p() {
        const GB: u64 = 1 << 30;
        // A 16 GB PC as Windows counts it (the 7 Dec report's: 15 GiB and more).
        let sixteen = 15 * GB + 900 * (1 << 20);
        let c = Choices { output: 3, ..Choices::default() };
        let mut fixed = c.clone();
        let f = ram_output(&c, &mut fixed, sixteen).expect("told");
        assert_eq!(f.key, "ram_output");
        assert!(f.issue.contains("with 16 GB of memory"), "{}", f.issue);
        assert_eq!(fixed.output, OUTPUT_1440P);
        // The game's own output is 4K too.
        assert!(ram_output(&Choices { output: 0, ..Choices::default() }, &mut c.clone(), sixteen).is_some());
        // An 8 GB card's 1080p fix stands (lower than 1440p).
        let mut small = Choices { output: OUTPUT_1080P, ..c.clone() };
        assert!(ram_output(&c, &mut small, sixteen).is_some());
        assert_eq!(small.output, OUTPUT_1080P);
        for (c, ram) in [
            (Choices { output: 3, ..Choices::default() }, 32 * GB),
            (Choices { output: 2, ..Choices::default() }, sixteen),
            (Choices { output: 3, series_s: true, ..Choices::default() }, sixteen),
        ] {
            assert_eq!(ram_output(&c, &mut c.clone(), ram), None, "{c:?} {ram}");
        }
    }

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
        // The shader-heap advice is NVIDIA's alone (seen on an RX 7900 XTX).
        use crate::launcher::choices::Maker;
        assert!(driver_fix(Maker::NvidiaRtx).contains("shader heap"));
        assert!(!driver_fix(Maker::Amd).contains("NVIDIA") && !driver_fix(Maker::Amd).contains("shader heap"));
        assert!(!driver_fix(Maker::Other).contains("NVIDIA"));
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
            // G4 (2026-12-06).
            ("+0x2279daa", "memory_check"),
        ] {
            assert_eq!(explain(&stop(at), Some(0x8000_0003)).unwrap().key, key, "{at}");
        }
        // The same stops from Mudskipper's engine, its image named as it names
        // it (G4, 2026-12-06: the RX 7900 XTX report).
        let mud = "Mudskipper: unhandled exception 0x80000003 at mudskipper-image-0123456789abcdef.dll+0x2219650";
        assert_eq!(explain(mud, None).unwrap().key, "game_memory");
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
