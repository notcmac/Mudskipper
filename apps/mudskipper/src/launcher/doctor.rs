//! What stands between a player and a game that runs, in plain words with
//! its fix: found before play ([`before_play`], choices this card cannot
//! carry, each with the choice that fixes it), and after a run that ended
//! badly ([`explain`], what its output says went wrong). Players who are
//! given only `mudskipper.exe` read these, not the logs (an RTX 4060 at 4K
//! played at 3 frames a second, an RX 9070 XT started a lone copy of the
//! game's executable: 2026-12-06).

use mudskipper_core::i18n::{format as tf, text as t};

use super::choices::{Choices, GRAPHICS};

/// One thing found: a short name (to tell the same findings apart), what
/// is wrong and how to fix it, in the display language (`launcher.doctor.*`
/// since 2026-12-22: these are the words of the launcher's own boxes before
/// Play and after a crash, and were English alone).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Finding {
    pub key: &'static str,
    pub issue: String,
    pub fix: String,
}

/// The finding `key` with the text of `launcher.doctor.<at>.issue` and `.fix`,
/// where neither has anything put in.
macro_rules! finding {
    ($key:literal, $at:literal) => {
        Finding { key: $key, issue: t(concat!("launcher.doctor.", $at, ".issue")).to_owned(), fix: t(concat!("launcher.doctor.", $at, ".fix")).to_owned() }
    };
}

/// A card under this much memory is one of 10 GB or less: the 8 GB class
/// (as `mudskipper_gpu::fit`'s small card).
const SMALL_CARD: u64 = 10_752 << 20;
/// The graphics preset above the console's (`choices::GRAPHICS`).
const HIGH: usize = 3;
/// The lowest graphics preset.
const LOW: usize = 0;
/// The 1080p output ([`OUTPUTS`]).
const OUTPUT_1080P: usize = 1;
// (`OUTPUT_1440P` went with `ram_output`, 2026-12-08.)

/// The output's height in lines for an index of [`OUTPUTS`] (the game's
/// own: 4K).
fn height(output: usize) -> u32 {
    super::outputs::lines(output)
}

/// The card the game runs on, as the launcher found it: PCI vendor, name
/// and own memory in bytes (`mudskipper_gpu::maker::pc`).
pub(super) type Card<'a> = Option<(u32, &'a str, u64)>;

/// Whether a card can run the game at all: DirectX 12 Ultimate (ray tracing
/// hardware, mesh shaders, shader model 6.6). NVIDIA's GTX cards and Intel's
/// own processor graphics cannot (cmac's guide: "not supported"); an AMD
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
        None => found.push(finding!("no_card", "no_card")),
        Some((vendor, name, _)) if !able(vendor, name) => found.push(Finding {
            key: "card",
            issue: tf("launcher.doctor.card.issue", &[&name]),
            fix: t("launcher.doctor.card.fix").to_owned(),
        }),
        _ => {}
    }
    if let Some(memory) = card.map(|(_, _, m)| m).filter(|&m| m < SMALL_CARD) {
        let gb = crate::launcher::pc::gigabytes(memory);
        let lines = height(c.output_in_effect());
        if lines > 1080 && !c.series_s {
            found.push(Finding {
                key: "output",
                // (Above 1080p it needs more of the card's memory than Windows
                // gives it, about 5 GB on an 8 GB card; the rest spills into
                // the PC's memory.)
                issue: tf("launcher.doctor.output.issue", &[&super::outputs::name(c.output_in_effect()), &gb]),
                fix: t("launcher.doctor.output.fix").to_owned(),
            });
            fixed.output = OUTPUT_1080P;
        }
        if c.graphics == HIGH || super::more_better::of(c).is_some_and(|p| !p.levels.is_empty()) {
            let level = if c.graphics == HIGH { t("menu.choice.high") } else { super::choices::shown(GRAPHICS[c.graphics.min(GRAPHICS.len() - 1)].1) };
            found.push(Finding {
                key: "graphics",
                issue: tf("launcher.doctor.graphics.issue", &[&level, &gb]),
                fix: tf("launcher.doctor.graphics.fix", &[&t("menu.choice.low")]),
            });
            super::more_better::choose(&mut fixed, LOW);
        }
        // With the card memory plan's words since 2026-12-06 (an RTX 4060
        // with ray tracing on held 107% of what Windows gave it): what the
        // card gives a game, the 85% aim and what fits (`memory::advice`).
        // Cmac's levels are checked against the plan; an AMD card is told
        // as before, ray tracing being on or off there.
        // (With the output and graphics fixed above since 2026-12-24: rays that fit then stay.)
        let plan = super::memory::plan(&fixed, memory >> 20, 0);
        if c.ray_tracing && plan.rt_fits == 0 {
            found.push(Finding {
                key: "ray_tracing",
                // (The plan's own words, `memory::advice`, are the run's and
                // `mudskipper doctor`'s: too much for a box, 2026-12-22.)
                issue: tf("launcher.doctor.ray_tracing.issue", &[&gb]),
                fix: t("launcher.doctor.ray_tracing.fix").to_owned(),
            });
            fixed.ray_tracing = false;
            fixed.rt_level = 0;
        }
    }
    let mut kept = Vec::new();
    for part in c.extra.split([';', '\n']).map(str::trim).filter(|p| !p.is_empty()) {
        let named = part.split_once('=').map(|(k, _)| k.trim()).filter(|k| {
            // (`CMAC_`, the CMAC Engine's switch names, and since 2026-12-12 its old prefix, `super::legacy`.)
            // (And the launcher's own kept F1 values, `ini.` and `start.`: its Experimental
            // and other F1 rows, 2026-12-20; flagged and taken out before.)
            let lower = k.to_ascii_lowercase();
            lower.starts_with("ini.")
                || lower.starts_with("start.")
                || mudskipper_core::names::setting(k).is_some()
                || k.to_ascii_uppercase().starts_with("CMAC_")
                || super::legacy::switch(&k.to_ascii_uppercase()).is_some()
        });
        if named.is_some() {
            kept.push(part);
        } else {
            found.push(Finding {
                key: "extra",
                issue: tf("launcher.doctor.extra.issue", &[&part]),
                fix: tf("launcher.doctor.extra.fix", &[&part]),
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
    // A fixed size since 2026-12-13 (the PC Checks page's rule,
    // 28000 MB: `pcchecks::PAGE_FLOOR_MB`); before, "let Windows manage it,
    // or set it to 64 GB or more".
    let want = super::pcchecks::page_target_mb(ram);
    // (2026-12-22. The page by the name on its tab, Ready Check: there is no "PC Checks" to look for.)
    let page_fix = tf("launcher.doctor.page_file.fix", &[&want]);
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
                issue: t("launcher.doctor.page_file.none").to_owned(),
                fix: page_fix.clone(),
            });
        // (Under 28000 MB since 2026-12-13, as the PC Checks page;
        // under 64 GB with the memory before.)
        } else if grows.is_empty() && set_mb < super::pcchecks::PAGE_FLOOR_MB {
            found.push(Finding {
                key: "page_file",
                issue: tf("launcher.doctor.page_file.small", &[&(set_mb >> 10), &(ram / GB), &((ram + (set_mb << 20)) / GB)]),
                fix: page_fix.clone(),
            });
        }
    }
    let system = std::env::var("SystemDrive").ok().and_then(|d| d.chars().next()).unwrap_or('C').to_ascii_uppercase();
    for &(drive, bytes) in free {
        let page_file_here = grows.iter().any(|&g| g == drive || (g == '?' && drive == system));
        let need = if page_file_here { CACHES_NEED + 8 * GB } else { CACHES_NEED };
        if bytes < need {
            found.push(Finding {
                // Under [`BLOCKING_FREE`] Play waits ([`blocking`]); above it only told.
                key: if bytes < BLOCKING_FREE { "disk_full" } else { "disk" },
                issue: tf(
                    if page_file_here { "launcher.doctor.disk.issue_page" } else { "launcher.doctor.disk.issue" },
                    &[&drive, &format!("{:.1}", bytes as f64 / GB as f64)],
                ),
                fix: tf("launcher.doctor.disk.fix", &[&(need / GB), &drive]),
            });
        }
    }
    found
}

/// The room the files made on this PC take, a little generous: the engine, DLSS, FSR and XeSS
/// unpacked (0.4 GB), the engine's own cache once everything is prepared (7.6 GB: 4 GB of read
/// archives, 2.4 GB of pipelines, 1 GB of shaders), the driver's cache beside them and the logs.
const CACHES_NEED: u64 = 16 << 30;

/// Free space under which the page file's and caches' drive stops Play
/// rather than only being told: Ready Check's red line for it. It was 20 GB
/// (Round 5 R5-1.3, 2026-12-07) while the check was asked for by hand; as it
/// runs at every Play, a player whose shaders are made already is not kept
/// from a game that has room.
const BLOCKING_FREE: u64 = 5 << 30;

/// The one of `found` that stops Play until it is fixed: a drive with less
/// than [`BLOCKING_FREE`] (Round 5 R5-1.3, 2026-12-07) while the game is still
/// to be `prepared` (asked only then: `cmac::prepared` reads the cache). The
/// rest are questions the player may answer "play as set".
pub(super) fn blocking(found: &[Finding], prepared: impl FnOnce() -> bool) -> Option<&Finding> {
    found.iter().find(|f| f.key == "disk_full").filter(|_| !prepared())
}

// (`ram_output`, 4K on 16 GB of memory told before play with the RAM tier
// asked for: gone 2026-12-08 with the tier system.)

/// The drive of the user's app data, where the engine is unpacked and the caches are.
fn data_drive() -> char {
    let home = super::home().ok().and_then(|h| h.to_string_lossy().chars().next());
    home.filter(char::is_ascii_alphabetic).unwrap_or('C').to_ascii_uppercase()
}

/// The part of [`system_now`] Play asks for by itself: the free space alone.
pub(super) fn disk_now() -> Vec<Finding> {
    system_now().into_iter().filter(|f| matches!(f.key, "disk" | "disk_full")).collect()
}

/// [`system`] for this PC (S3.6, 2026-12-06): its memory, the page file
/// setting from the registry, and the free space of the drive of the
/// user's app data (where the caches are). Asked for whole before play with
/// `MUD_PREPLAY_SYSTEM=1` ([`system_checks`]), the free space always
/// ([`disk_now`]); the `doctor` command tells them always.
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
    // (The same reading as cmac's commit ceiling: one entry a line here.)
    let paging = super::cmac::paging_files().map(|s| s.replace('\0', "\n"));
    let drive = data_drive();
    let root = wide(&format!("{drive}:\\"));
    let mut available = 0u64;
    // SAFETY: a NUL-terminated root; Windows fills the one count asked for.
    let ok = unsafe { GetDiskFreeSpaceExW(root.as_ptr(), &mut available, std::ptr::null_mut(), std::ptr::null_mut()) };
    let free: Vec<(char, u64)> = (ok != 0).then_some((drive, available)).into_iter().collect();
    let mut found = system(m.ullTotalPhys, paging.as_deref(), &free);
    // The memory's speed (the master plan's G3, 2026-12-06): the advisor's
    // check, for both engines here.
    found.extend(ram_speed(crate::advisor::ram_below_rated()));
    found
}

/// The memory running below its rated speed (`crate::advisor`), as a
/// finding: only told, the fix is the firmware's (added 2026-12-06, G3).
pub(super) fn ram_speed(speed: Option<(u16, u16)>) -> Option<Finding> {
    let (configured, rated) = speed?;
    Some(Finding {
        key: "ram_speed",
        issue: tf("launcher.doctor.ram_speed.issue", &[&configured, &rated]),
        fix: t("launcher.doctor.ram_speed.fix").to_owned(),
    })
}

/// Whether Play checks the page file and the memory's speed too ([`system_now`]):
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
/// `lines`, on Mudskipper's engine (an AMD card) or cmac's: from play logs
/// (an RX 9070 XT at 4K, FSR Performance: 11-12 GB in use; cmac keeps less
/// with its streaming budget). Rough, for [`sharing`] only.
fn needs_mb(lines: u32) -> u64 {
    match lines {
        2160.. => 10_000,
        1440.. => 8_000,
        _ => 6_000,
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
    let ours = |who: &str| ["cmac.exe", "mudskipper.exe"].iter().any(|o| who.eq_ignore_ascii_case(o));
    let named: Vec<&(String, u64)> =
        users.iter().filter(|(who, b)| *b >= 256 * MB && !who.starts_with("pid ") && !ours(who)).collect();
    let total: u64 = named.iter().map(|(_, b)| b).sum();
    let left = (memory / MB).saturating_sub(total / MB).saturating_sub(800);
    let need = needs_mb(height(c.output_in_effect()));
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
    let mut issue = tf("launcher.doctor.sharing.issue", &[&gb(total), &name, &gb(memory), &list.join(", ")]);
    if past {
        issue = format!("{issue} {}", t("launcher.doctor.sharing.past"));
    }
    Some(Finding { key: "sharing", issue, fix: t(if discord { "launcher.doctor.sharing.fix_discord" } else { "launcher.doctor.sharing.fix" }).to_owned() })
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

/// Those of `found` the player has not kept as set before: `declined` holds
/// the [`keys`] of all they have, each good for one finding (two wrong Extra
/// settings are two).
pub(super) fn unanswered(found: Vec<Finding>, declined: &str) -> Vec<Finding> {
    let mut answered: Vec<&str> = declined.split(',').map(str::trim).collect();
    found.into_iter().filter(|f| answered.iter().position(|key| *key == f.key).map(|at| answered.swap_remove(at)).is_none()).collect()
}

/// `c` with the fixes of `found` alone, where `fixed` ([`before_play`]) has
/// those of everything: what the player kept as set stays so.
pub(super) fn only_fixed(c: &Choices, fixed: &Choices, found: &[Finding]) -> Choices {
    let mut only = c.clone();
    for f in found {
        match f.key {
            "output" => only.output = fixed.output,
            "graphics" => super::more_better::choose(&mut only, LOW),
            "ray_tracing" => (only.ray_tracing, only.rt_level) = (fixed.ray_tracing, fixed.rt_level),
            "extra" => only.extra.clone_from(&fixed.extra),
            _ => {}
        }
    }
    only
}

/// The game's own stops (`int3`, exception `0x80000003`) by their place in
/// its executable, what each means and its fix: cmac's troubleshooting guide
/// (`nvidia/cmac/docs/troubleshooting-and-crashes.md`, section 3), the same
/// executable under either engine. Added 2026-12-06 so that a failed run
/// says why; told without naming any of the game's files (the repo names
/// none).
// (7 since `memory_check`, G4, 2026-12-06.)
const STOPS: [(&[&str], &str, &str, &str); 7] = [
    // (Some downloads leave a file out.)
    (&["+0x3e42541"], "files", "launcher.doctor.files.issue", "launcher.doctor.files.fix"),
    (&["+0x247af2d"], "output", "launcher.doctor.start_size.issue", "launcher.doctor.start_size.fix"),
    (&["+0x2237178", "+0x2237320"], "package", "launcher.doctor.package.issue", "launcher.doctor.package.fix"),
    (&["+0x1ce6e13", "+0x29defb1", "+0x1330a44", "+0x1330a4a"], "damaged", "launcher.doctor.damaged.issue", "launcher.doctor.damaged.fix"),
    (&["+0x4dcbc9d"], "audio", "launcher.doctor.audio.issue", "launcher.doctor.audio.fix"),
    // The master plan's G4 (2026-12-06): the one stop in the reviewed bug
    // reports the doctor did not know, an RTX 4060 of 8 GB with ray tracing
    // on, 107% of the card's share and 93% of the PC's memory in use when
    // the game stopped at its own check (bug report rtx4060-vram-rt). An
    // offset in the title, so it reads the same from either engine.
    (&["+0x2279daa"], "memory_check", "launcher.doctor.memory_check.issue", "launcher.doctor.memory_check.fix"),
    (&["+0x2215c35", "+0x23cf683"], "watchdog", "launcher.doctor.watchdog.issue", "launcher.doctor.watchdog.fix"),
];

/// The fix for a card the driver stopped (`explain`'s "driver"), by the
/// card's maker: the shader-heap advice is NVIDIA's alone (an AMD card's
/// driver has no such setting; seen on an RX 7900 XTX,
/// 2026-12-07), and host ray tracing on AMD is still a test.
///
/// None of them says to turn frame generation off, or to lower the picture
/// (2026-12-22: frame generation stays on, and a lower quality is
/// no fix; all three said both until then). Each ends with where the run's
/// logs are. (The words are the review's of that day.)
fn driver_fix(maker: crate::launcher::choices::Maker) -> &'static str {
    use crate::launcher::choices::Maker;
    t(match maker {
        Maker::NvidiaRtx => "launcher.doctor.driver.fix_nvidia",
        Maker::Amd => "launcher.doctor.driver.fix_amd",
        Maker::Other => "launcher.doctor.driver.fix",
    })
}

/// What a run's output `text` (the end of `launcher-output.txt`) and its
/// exit `code` (where known) say went wrong, and how to fix it; `None`
/// where nothing known is in them.
pub(super) fn explain(text: &str, code: Option<u32>) -> Option<Finding> {
    let has = |needle: &str| text.contains(needle);
    let lower = text.to_ascii_lowercase();
    let stopped = has("unhandled exception 0x80000003") || code == Some(0x8000_0003);
    // The game's own watchdog first (2026-12-22): it may end the game with an
    // access violation, and what the game says after that is no cause.
    if super::crash::by_the_watchdog(text) {
        return Some(finding!("watchdog", "watchdog"));
    }
    if stopped
        && let Some((_, key, issue, fix)) = STOPS.iter().find(|(at, ..)| at.iter().any(|a| has(a)))
    {
        return Some(Finding { key, issue: t(issue).to_owned(), fix: t(fix).to_owned() });
    }
    // cmac's own stop when a texture of the water has no copy on the card:
    // the game ran on a processor's own graphics, or an 8 GB card was full.
    if has("WaterTarget") || code == Some(0xC000_0409) {
        return Some(finding!("igpu", "igpu"));
    }
    if has("the title's own DLLs are missing") {
        // (Told without naming the DLLs: the run's own line names them, and no
        // game file is named in the repository, 2026-12-06. The fix names Home
        // alone, whose Browse takes the folder: Settings has had no row for the
        // game since its page of 2026-12-18.)
        return Some(finding!("folder", "folder"));
    }
    // The game stops itself when its own fixed memory pool is full: the
    // graphics levels above the console's on an RX 7900 XTX and an RTX 5070
    // Ti alike (2026-12-06); on a Series S also at its native size without
    // an upscaler (cmac's guide).
    if stopped && has("+0x2219650") {
        return Some(finding!("game_memory", "game_memory"));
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
            issue: t("launcher.doctor.driver.issue").to_owned(),
            fix: driver_fix(crate::launcher::choices::Maker::of_this_pc()).to_owned(),
        });
    }
    if has("0x800705AF") || lower.contains("commitment limit") || lower.contains("paging file is too small") {
        return Some(Finding {
            key: "page_file",
            // (The crash table's own words, 2026-12-22: the fixed size Ready Check
            // asks for and sets. "Let Windows manage it" was the advice until
            // 2026-12-13, and Ready Check asks to change that while the file
            // is small.)
            issue: t("launcher.crash.page_file.cause").to_owned(),
            fix: t("launcher.crash.page_file.fix").to_owned(),
        });
    }
    // (Not where the game ran and crashed, 2026-12-22: a refused file in its
    // log has nothing to do with it.)
    if !super::crash::reported(text) && (lower.contains("could not be started") || lower.contains("access is denied")) {
        return Some(finding!("blocked", "blocked"));
    }
    // (The CMAC Engine's words for it since 2026-12-12, as `cmac::find` writes them.)
    if lower.contains("cmac's files built into this program could not be unpacked") {
        return Some(Finding {
            key: "unpack",
            issue: t("launcher.doctor.unpack.issue").to_owned(),
            fix: tf("launcher.doctor.unpack.fix", &[&(CACHES_NEED >> 30), &data_drive()]),
        });
    }
    if has("unhandled exception") || has("panicked at") {
        // (Settings' Reset all since 2026-12-18, and the bug report in the one
        // log's place: Home > Console > Bug report.)
        return Some(finding!("crash", "crash"));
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
        // This PC's of 2026-12-06: cmac still open, an unnamed 1 GB, Discord
        // 0.7 GB and a wallpaper 0.4 GB: nothing to tell.
        let here = vec![
            ("cmac.exe".to_owned(), 1163 * MB),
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
        // On an 8 GB card 2.2 GB leaves cmac too little at 1080p.
        let rtx = Choices { output: 1, maker: crate::launcher::choices::Maker::NvidiaRtx, ..Choices::default() };
        assert!(sharing(&rtx, RTX_4060, &two).is_some());
        assert_eq!(sharing(&c, None, &users), None);
    }

    /// S1.3d (2026-12-06): other programs that alone push the choices past
    /// the tier's aim are what is in the way; nothing else is.
    #[test]
    fn other_programs_that_push_the_choices_past_the_aim_are_told() {
        use crate::launcher::choices::Maker;
        // 2026-12-22. An AMD card on cmac's plan (one engine for both makers):
        // 8 GB at 1080p fits the aim with the card to itself; 1 GB held by
        // others puts it past. 16 GB at 4K has room for that 1 GB.
        let amd = Choices { maker: Maker::Amd, output: 3, ray_tracing: false, ..Choices::default() };
        let small = Choices { output: 1, ..amd.clone() };
        assert!(past_the_aim(&small, 8_176, 1_024));
        assert!(!past_the_aim(&small, 8_176, 0), "nothing held");
        assert!(!past_the_aim(&amd, 16_303, 1_024), "room enough");
        // A 6 GB card at 1080p does not fit with nothing held: the others
        // are not what stands in the way (`before_play` tells that one).
        assert!(!past_the_aim(&small, 6_144, 1_024));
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
        // A fixed size since 2026-12-13: 40960 MB with 16 GB of memory, and
        // 28000 MB is enough whatever the memory.
        assert!(small[0].fix.contains("fixed 40960 MB") && small[0].fix.contains("sysdm.cpl"), "{}", small[0].fix);
        assert!(system(32 * GB, Some("C:\\pagefile.sys 28000 28000"), &[('C', 400 * GB)]).is_empty());
        assert_eq!(keys(system(32 * GB, Some("C:\\pagefile.sys 16384 27000"), &[])), ["page_file"]);
        // Unreadable: nothing said of it.
        assert!(system(16 * GB, None, &[]).is_empty());
        // The disk: 16 GB for the caches, 24 where Windows grows its page file.
        // Under 5 GB free Play waits while the shaders are still to be made.
        let low = system(32 * GB, Some("D:\\pagefile.sys 65536 65536"), &[('C', 5 * GB)]);
        assert_eq!(keys(low.clone()), ["disk"]);
        assert_eq!(blocking(&low, || unreachable!("not asked")), None, "5 GB free: told, not waited on");
        assert!(low[0].fix.contains("16 GB on drive C:"), "{}", low[0].fix);
        let full = system(32 * GB, Some("D:\\pagefile.sys 65536 65536"), &[('C', 5 * GB - 1)]);
        assert_eq!(keys(full.clone()), ["disk_full"]);
        assert_eq!(blocking(&full, || false), Some(&full[0]));
        assert_eq!(blocking(&full, || true), None, "all made: a question, which is asked once");
        assert!(unanswered(full, "disk_full").is_empty());
        assert!(system(32 * GB, Some("D:\\pagefile.sys 65536 65536"), &[('C', 20 * GB)]).is_empty());
        let grows = system(32 * GB, Some("C:\\pagefile.sys 0 0"), &[('C', 20 * GB)]);
        assert_eq!(keys(grows.clone()), ["disk"]);
        assert!(grows[0].fix.contains("24 GB on drive C:"), "{}", grows[0].fix);
        assert!(blocking(&system(32 * GB, Some("C:\\pagefile.sys 0 0"), &[('C', 4 * GB)]), || false).is_some());
    }

    /// A check that is new to the player asks about itself alone: what they kept as set is not
    /// told again, and not changed by the new one's fix.
    #[test]
    fn what_was_kept_as_set_is_not_asked_or_fixed_again() {
        let c = Choices { output: 3, graphics: HIGH, ray_tracing: false, extra: "nonsense".into(), ..Choices::default() };
        let (found, fixed) = before_play(&c, RTX_4060);
        assert_eq!(keys(&found), "output,graphics,extra");
        assert_eq!(unanswered(found.clone(), ""), found, "nothing answered yet");
        assert_eq!(only_fixed(&c, &fixed, &found), fixed);
        // The whole list an earlier launcher kept, in any order; one more, one less.
        assert!(unanswered(found.clone(), "sharing,graphics,output,extra\r\n").is_empty());
        let new = unanswered(found, "output,graphics");
        assert_eq!(keys(&new), "extra");
        assert_eq!(only_fixed(&c, &fixed, &new), Choices { extra: String::new(), ..c.clone() });
        // Something only told is no fix, whatever else could be fixed.
        let full = system(32 << 30, None, &[('C', 1 << 30)]);
        assert_eq!(only_fixed(&c, &fixed, &full), c);
        // A second wrong Extra setting is another finding.
        let two = before_play(&Choices { output: 1, ray_tracing: false, extra: "nonsense; FOO=1".into(), ..Choices::default() }, RTX_4060).0;
        assert_eq!(keys(&unanswered(two.clone(), "extra")), "extra");
        assert!(unanswered(two, "extra,extra").is_empty());
    }

    /// Play's own look is the free space alone, and files that could not be unpacked name the
    /// room needed on the drive they go to.
    #[test]
    fn play_looks_at_the_free_space_by_itself() {
        assert!(disk_now().iter().all(|f| f.key.starts_with("disk")));
        let unpack = explain("CMAC's files built into this program could not be unpacked: os error 112", None).unwrap();
        assert_eq!(unpack.key, "unpack");
        assert!(unpack.fix.contains(&format!("16 GB on drive {}:", data_drive())), "{}", unpack.fix);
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
        // (Ray tracing off: on by default since 2026-12-18.)
        let c = Choices { output: 3, fsr: 1, ray_tracing: false, ..Choices::default() };
        let (found, fixed) = before_play(&c, RTX_4060);
        assert_eq!(keys(&found), "output");
        assert!(found[0].issue.contains("4K") && found[0].issue.contains("8 GB"), "{}", found[0].issue);
        assert_eq!(fixed.output, OUTPUT_1080P);
        // High graphics too; ray tracing fits at 1080p since 2026-12-24, not at 4K.
        let c = Choices { output: 1, graphics: HIGH, ray_tracing: true, ..Choices::default() };
        let (found, fixed) = before_play(&c, RTX_4060);
        assert_eq!(keys(&found), "graphics");
        assert_eq!((fixed.graphics, fixed.ray_tracing), (LOW, true));
        let c = Choices { output: 3, series_s: true, ray_tracing: true, ..Choices::default() };
        let (found, fixed) = before_play(&c, RTX_4060);
        assert_eq!((keys(&found).as_str(), fixed.ray_tracing), ("ray_tracing", false));
        // Fine at 1080p, and on a Series S (its own lower size).
        assert!(before_play(&Choices { output: 1, ray_tracing: false, ..Choices::default() }, RTX_4060).0.is_empty());
        assert!(before_play(&Choices { output: 3, series_s: true, ray_tracing: false, ..Choices::default() }, RTX_4060).0.is_empty());
    }

    #[test]
    fn a_card_the_game_cannot_run_on_is_told_with_nothing_to_fix() {
        let c = Choices { output: 1, ray_tracing: false, ..Choices::default() };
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
        let c = Choices { extra: "MUD_DLSS=1; nonsense; CMAC_RESOLUTION=1920x1080; FOO=1".into(), ..Choices::default() };
        let (found, fixed) = before_play(&c, RTX_5070_TI);
        assert_eq!(keys(&found), "extra,extra");
        assert_eq!(fixed.extra, "MUD_DLSS=1; CMAC_RESOLUTION=1920x1080");
    }

    #[test]
    fn logs_of_known_failures_are_explained() {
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
        assert!(driver_fix(Maker::NvidiaRtx).contains("when Windows asks for permission"));
        assert!(!driver_fix(Maker::Amd).contains("NVIDIA") && !driver_fix(Maker::Amd).contains("when Windows asks"));
        assert!(!driver_fix(Maker::Other).contains("NVIDIA"));
        // (2026-12-22: frame generation stays on, and a lower quality is
        // no fix. None says to turn it off or to lower the picture, and each says
        // where the run's logs are.)
        for maker in [Maker::NvidiaRtx, Maker::Amd, Maker::Other] {
            let fix = driver_fix(maker);
            let lower = fix.to_ascii_lowercase();
            assert!(!lower.contains("frame generation") && !lower.contains("lower output"), "{maker:?}: {fix}");
            assert!(fix.contains("Report a problem") && fix.contains("launcher-output.txt"), "{maker:?}: {fix}");
        }
        assert_eq!(explain("Mudskipper: unhandled exception 0xc0000005 at x.dll+0x10", None).unwrap().key, "crash");
        assert!(explain("INFO all well", Some(1)).is_none());
    }

    /// 2026-12-22. The fixes send the player to places the launcher has:
    /// Ready Check, Home, Settings' Reset all and Report a problem in the left
    /// panel (the Console tab's Bug report until 2026-12-26). They named the PC
    /// Checks page, Settings > Game & tools and Settings > Performance > Restore
    /// defaults, none of which is there to find, and a page file Windows manages,
    /// which Ready Check asks to change.
    #[test]
    fn the_fixes_name_places_the_launcher_has() {
        const GB: u64 = 1 << 30;
        let small = system(16 * GB, Some("C:\\pagefile.sys 4096 16384"), &[]);
        let lone = "Error: the title's own DLLs are missing: a.dll not in C:\\Users\\x\\Downloads";
        let fixes = [
            small[0].fix.clone(),
            explain(lone, Some(1)).unwrap().fix,
            explain("error 0x800705AF", Some(1)).unwrap().fix,
            explain("Mudskipper: unhandled exception 0xc0000005 at x.dll+0x10", None).unwrap().fix,
        ];
        for fix in &fixes {
            for gone in ["PC Checks", "Game & tools", "Settings > Performance", "Let Windows manage", "launcher-output.txt"] {
                assert!(!fix.contains(gone), "{gone}: {fix}");
            }
        }
        assert!(fixes[0].contains("Ready Check") && fixes[2].contains("Ready Check"));
        assert!(fixes[1].contains("that folder on the Play page"), "{}", fixes[1]);
        assert!(fixes[3].contains("Settings > Reset all") && fixes[3].contains("Report a problem, on the Play page"), "{}", fixes[3]);
    }

    #[test]
    fn cmacs_known_stops_are_explained() {
        let stop = |at: &str| format!("cmac: unhandled exception 0x80000003 at cmac-image-0123456789abcdef.dll{at}");
        for (at, key) in [
            ("+0x3e42541", "files"),
            ("+0x247af2d", "output"),
            ("+0x2237320", "package"),
            ("+0x29defb1", "damaged"),
            // Another port.
            ("+0x1330a44", "damaged"),
            ("+0x1330a4a", "damaged"),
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

    /// 2026-12-22. A record of 2026-12-20: the watchdog ended the game with an
    /// access violation, and four seconds later the game's own reporter
    /// failed a check of the memory pool. It was told as "graphics too high".
    #[test]
    fn the_watchdog_is_told_whatever_comes_after_it() {
        let image = "cmac-image-0123456789abcdef.dll";
        let first = format!(
            "cmac: unhandled exception 0xc0000005 at {image}+0x29e0880 (write 0x0: nothing mapped there)\n  #0  {image}+0x29e0880\n  #1  {image}+0x2215c35\n"
        );
        let after = format!("cmac: unhandled exception 0x80000003 at {image}+0x2219650 (breakpoint)\n  #0  {image}+0x2219650\n");
        assert_eq!(explain(&format!("{first}{after}"), Some(0xC000_0005)).unwrap().key, "watchdog");
        assert_eq!(explain(&first, Some(0xC000_0005)).unwrap().key, "watchdog");
        assert_eq!(explain(&after, Some(0x8000_0003)).unwrap().key, "game_memory", "alone it is what it says");
        // A refused file in the log of a game that ran and crashed is not why.
        let refused = "WARN a mod was not read: Access is denied. (os error 5)\n";
        assert_eq!(explain(refused, Some(1)).unwrap().key, "blocked");
        assert_eq!(explain(&format!("{refused}cmac: unhandled exception 0xc0000005 at x.dll+0x10"), None).unwrap().key, "crash");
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
