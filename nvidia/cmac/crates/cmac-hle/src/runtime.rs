//! Process-wide state the implementations need.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

static MAIN_IMAGE_BASE: AtomicUsize = AtomicUsize::new(0);

/// Records where the title's main image is mapped. The title expects
/// `GetModuleHandle(NULL)` and friends to return this, not our own exe.
pub fn set_main_image(base: usize) {
    MAIN_IMAGE_BASE.store(base, Ordering::Release);
}

pub fn main_image() -> Option<usize> {
    match MAIN_IMAGE_BASE.load(Ordering::Acquire) {
        0 => None,
        base => Some(base),
    }
}

/// The `SizeOfImage` of the image mapped at `base`.
pub(crate) fn image_size(base: usize) -> usize {
    // SAFETY: a mapped image keeps its headers: `e_lfanew` at 0x3c, and the
    // 64-bit optional header's `SizeOfImage` at NT headers + 0x50.
    unsafe {
        let nt = base + ((base + 0x3c) as *const u32).read_unaligned() as usize;
        ((nt + 0x50) as *const u32).read_unaligned() as usize
    }
}

/// Original file of each title image we mapped, by base address.
static IMAGE_PATHS: Mutex<Vec<(usize, PathBuf)>> = Mutex::new(Vec::new());

/// Records the file a title image was mapped from: the title asks for its
/// own path (`GetModuleFileName`) to find its data, and must not get our
/// cache copy.
pub fn set_image_path(base: usize, path: &Path) {
    let path = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
    let mut paths = IMAGE_PATHS.lock().unwrap_or_else(|e| e.into_inner());
    paths.retain(|(b, _)| *b != base);
    paths.push((base, path));
}

/// Forgets a title image that was unmapped again.
pub fn forget_image(base: usize) {
    let mut paths = IMAGE_PATHS.lock().unwrap_or_else(|e| e.into_inner());
    paths.retain(|(b, _)| *b != base);
}

pub fn image_path(base: usize) -> Option<PathBuf> {
    let paths = IMAGE_PATHS.lock().unwrap_or_else(|e| e.into_inner());
    paths
        .iter()
        .find(|(b, _)| *b == base)
        .map(|(_, p)| p.clone())
}

/// The title image whose original file is called `file` (any case).
pub fn image_named(file: &str) -> Option<usize> {
    let paths = IMAGE_PATHS.lock().unwrap_or_else(|e| e.into_inner());
    paths
        .iter()
        .find(|(_, p)| p.file_name().is_some_and(|n| n.eq_ignore_ascii_case(file)))
        .map(|(b, _)| *b)
}

/// Maps a title DLL the title loads itself (`LoadLibrary`) and returns its
/// base; `Ok(None)` if `file` is not one of the title's DLLs.
pub type TitleDllLoader = Box<dyn Fn(&str) -> Result<Option<usize>, String> + Send + Sync>;

static TITLE_DLL_LOADER: std::sync::OnceLock<TitleDllLoader> = std::sync::OnceLock::new();

/// Set once, by whoever mapped the title (it knows the folders and the
/// resolver); later calls are ignored.
pub fn set_title_dll_loader(loader: TitleDllLoader) {
    let _ = TITLE_DLL_LOADER.set(loader);
}

pub fn load_title_dll(file: &str) -> Result<Option<usize>, String> {
    TITLE_DLL_LOADER.get().map_or(Ok(None), |load| load(file))
}

/// What the title's manifest (`MicrosoftGame.config` beside its executable)
/// says about it, and where its persistent local storage lives.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Title {
    pub id: u32,
    /// The store's product id (empty if the manifest has none).
    pub store_id: String,
    /// Persistent local storage: our folder for it and the title's quota.
    /// Game saves live beside it ([`Title::saves`]).
    pub storage: PathBuf,
    pub storage_bytes: u64,
}

impl Title {
    /// Id, store id and storage quota from the manifest (zero or empty
    /// where it has none); the storage folder is left for the caller.
    pub fn from_manifest(text: &str) -> Title {
        let elements = elements(text);
        let get = |path: &str| {
            elements
                .iter()
                .find(|(p, _)| p == path)
                .map(|(_, text)| text.as_str())
        };
        // The manifest may spell the id with a `0x` prefix or with spaces
        // inside it (`0x0000 1234`); both used to fail the parse and the
        // title silently became id 0.
        let id = get("Game/TitleId").and_then(|v| {
            let digits: String = v.chars().filter(|c| !c.is_whitespace()).collect();
            let digits = digits
                .strip_prefix("0x")
                .or_else(|| digits.strip_prefix("0X"))
                .unwrap_or(&digits);
            u32::from_str_radix(digits, 16).ok()
        });
        let storage_mb = get("Game/PersistentLocalStorage/SizeMB").and_then(|v| v.parse().ok());
        Title {
            id: id.unwrap_or(0),
            store_id: get("Game/StoreId").unwrap_or_default().to_owned(),
            storage: PathBuf::new(),
            // Saturating: `SizeMB * 1 MiB` wraps in u64 once SizeMB >= 2^44
            // (for example 2^44 wraps to 0). Clamp overflowing manifests to
            // the largest MiB-aligned value below u64::MAX.
            // (2026-12-11, round 4 upstream sync: upstream #3327's
            // `u64::MAX & !mask` written as `!mask`, the same value, for
            // clippy's `identity_op`.)
            storage_bytes: storage_mb
                .unwrap_or(0_u64)
                .checked_mul(1_u64 << 20)
                .unwrap_or(!((1_u64 << 20) - 1)),
        }
    }

    /// Where game saves live: next to persistent local storage, under the
    /// data directory, never the cache.
    pub fn saves(&self) -> PathBuf {
        self.storage.with_file_name("saves")
    }

    /// The layer's settings file for the title (`crate::settings`): beside
    /// the saves.
    pub fn settings_file(&self) -> PathBuf {
        self.storage.with_file_name("settings.ini")
    }

    // From LarpCity (larpcity/larp, GPL-3.0-or-later) #3313 (2566fff2, zorde23): the progress file's place (2026-12-11, round 6 upstream sync).
    /// The achievement progress the title reported (`crate::achievements`):
    /// beside the settings.
    pub fn achievements_file(&self) -> PathBuf {
        self.storage.with_file_name(crate::achievements::FILE)
    }
}

/// The text of the title's manifest in its folder `dir`; `None` without one.
///
/// 2026-12-22, from vodka v0.9.0's 14ba971 (skuza-oss/vodka,
/// GPL-3.0-or-later, `crates/larp-game/src/manifest.rs`): the file is found in
/// any case of its letters (a folder may tell them apart), and as
/// `MicrosoftGame.config.txt`, what it is called once an editor has saved it
/// or a download has added the ending Windows hides. Our own: it is read as
/// UTF-16 too, as the launcher reads it since 2026-12-06. Without this the
/// title ran as 00000000 and its saves were kept under that id.
pub fn manifest(dir: &Path) -> Option<String> {
    let bytes = std::fs::read(manifest_file(dir)?).ok()?;
    let utf16 = |rest: &[u8], word: fn([u8; 2]) -> u16| {
        let words: Vec<u16> = rest.chunks_exact(2).map(|p| word([p[0], p[1]])).collect();
        String::from_utf16_lossy(&words)
    };
    Some(match &bytes[..] {
        [0xFF, 0xFE, rest @ ..] => utf16(rest, u16::from_le_bytes),
        [0xFE, 0xFF, rest @ ..] => utf16(rest, u16::from_be_bytes),
        [b, 0, ..] if *b != 0 => utf16(&bytes, u16::from_le_bytes),
        [0, b, ..] if *b != 0 => utf16(&bytes, u16::from_be_bytes),
        _ => String::from_utf8_lossy(&bytes).into_owned(),
    })
}

/// The manifest's file in `dir`: under its own name before one ending in
/// `.txt`.
fn manifest_file(dir: &Path) -> Option<PathBuf> {
    const NAMES: [&str; 2] = ["MicrosoftGame.config", "MicrosoftGame.config.txt"];
    let listed = || -> Vec<PathBuf> { std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect() };
    let mut there = None;
    NAMES.iter().find_map(|name| {
        let named = dir.join(name);
        if named.is_file() {
            return Some(named);
        }
        let there = there.get_or_insert_with(listed);
        there.iter().find(|p| p.file_name().is_some_and(|n| n.eq_ignore_ascii_case(name)) && p.is_file()).cloned()
    })
}

/// Each element of an XML text as its path from the root (`Game/TitleId`)
/// and its trimmed text up to the first child, the predefined entities
/// decoded; comments, CDATA sections, declarations and attributes are
/// skipped.
fn elements(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut path: Vec<&str> = Vec::new();
    let mut rest = text;
    while let Some(open) = rest.find('<') {
        rest = &rest[open..];
        let end = if rest.starts_with("<!--") {
            rest.find("-->").map(|e| e + 3)
        } else if rest.starts_with("<![CDATA[") {
            rest.find("]]>").map(|e| e + 3)
        } else {
            rest.find('>').map(|e| e + 1)
        };
        let Some(end) = end else { break };
        let tag = &rest[1..end - 1];
        rest = &rest[end..];
        if tag.starts_with(['!', '?']) {
            continue;
        }
        if let Some(name) = tag.strip_prefix('/') {
            if let Some(at) = path.iter().rposition(|n| *n == name.trim()) {
                path.truncate(at);
            }
            continue;
        }
        let closed = tag.ends_with('/');
        let name = tag
            .trim_end_matches('/')
            .split_whitespace()
            .next()
            .unwrap_or("");
        path.push(name);
        let body = rest[..rest.find('<').unwrap_or(rest.len())].trim();
        let body = [("&lt;", "<"), ("&gt;", ">"), ("&quot;", "\""), ("&apos;", "'"), ("&amp;", "&")]
            .iter()
            .fold(body.to_owned(), |b, (entity, c)| b.replace(entity, c));
        out.push((path.join("/"), body));
        if closed {
            path.pop();
        }
    }
    out
}

static TITLE: Mutex<Option<Title>> = Mutex::new(None);

pub fn set_title(title: Title) {
    *TITLE.lock().unwrap_or_else(|e| e.into_inner()) = Some(title);
}

/// The running title; the default (id 0, no storage) until set.
pub fn title() -> Title {
    TITLE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .unwrap_or_default()
}

/// Gives the process the console's millisecond timers. Titles pace
/// themselves with short waits (the title's audio mixer sleeps
/// about 4 ms per 5.3 ms block) and cannot tune the timer on the console;
/// a desktop process waits in 15.6 ms ticks unless it asks for finer ones,
/// and Windows 11 drops that request while the window is hidden unless the
/// process opts out. Process-wide, for the whole run.
pub fn use_console_timers() {
    use windows_sys::Win32::Media::timeBeginPeriod;

    disable_ecoqos();
    // SAFETY: process-wide timer resolution request.
    unsafe {
        timeBeginPeriod(1);
    }
}

/// `CMAC_DISABLE_ECOQOS` (on unless `0`): Windows may not run the process at
/// the saving speed it gives one whose window is covered or not in front
/// (EcoQoS). With `0` that is left to Windows, and only the timers above are
/// kept. All of it goes to Windows in one call: a later one with another mask
/// would take the first back.
///
/// From vodka (skuza-oss/vodka, GPL-3.0-or-later) v0.9.0
/// `crates/larp-hle/src/runtime.rs` (`LARP_DISABLE_ECOQOS`), 2026-12-22.
fn disable_ecoqos() {
    let setting = std::env::var("CMAC_DISABLE_ECOQOS").ok();
    let set = configure_throttling(setting.as_deref(), set_power_throttling);
    tracing::info!(
        on = !matches!(setting.as_deref().map(str::trim), Some("0")),
        set,
        "power: the process keeps its full speed and its timers when its window is covered (CMAC_DISABLE_ECOQOS)"
    );
}

/// Whether everything asked of `apply` was taken.
fn configure_throttling(setting: Option<&str>, mut apply: impl FnMut(u32) -> bool) -> bool {
    use windows_sys::Win32::System::Threading::{
        PROCESS_POWER_THROTTLING_EXECUTION_SPEED as SPEED,
        PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION as TIMER,
    };
    if setting.map(str::trim) == Some("0") {
        return apply(TIMER);
    }
    // If the combined update is rejected, apply each opt-out independently
    // so the 1 ms mixer timer opt-out is never dropped silently.
    apply(SPEED | TIMER) || {
        let speed = apply(SPEED);
        apply(TIMER) && speed
    }
}

fn set_power_throttling(mask: u32) -> bool {
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        PROCESS_POWER_THROTTLING_STATE, ProcessPowerThrottling, SetProcessInformation,
    };
    let keep = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: mask,
        StateMask: 0,
    };
    // SAFETY: the current process pseudo-handle and state are valid for this call.
    let ok = unsafe {
        SetProcessInformation(
            GetCurrentProcess(),
            ProcessPowerThrottling,
            (&raw const keep).cast(),
            size_of_val(&keep) as u32,
        )
    };
    if ok == 0 {
        let error = std::io::Error::last_os_error();
        tracing::debug!(mask, %error, "could not set process power throttling");
    }
    ok != 0
}

/// From vodka v0.9.0 (see [`disable_ecoqos`]).
#[cfg(test)]
#[test]
fn ecoqos_opt_out_preserves_timers_and_handles_older_windows() {
    use windows_sys::Win32::System::Threading::{
        PROCESS_POWER_THROTTLING_EXECUTION_SPEED as SPEED,
        PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION as TIMER,
    };
    let masks = |setting, success| {
        let mut calls = Vec::new();
        configure_throttling(setting, |mask| {
            calls.push(mask);
            success
        });
        calls
    };
    assert_eq!(masks(None, true), [SPEED | TIMER]);
    assert_eq!(masks(Some("1"), false), [SPEED | TIMER, SPEED, TIMER]);
    assert_eq!(masks(Some(" 0 "), true), [TIMER]);
    assert_eq!(masks(Some("0"), false), [TIMER]);
}

// (2026-12-11, round 3 upstream sync: upstream #4222's tests, turnip, 7c263453,
// at the end of the file, where clippy wants a test module.)
#[cfg(test)]
mod title_id_tests {
    use super::*;

    /// A `TitleId` spelled with a `0x` prefix (or with spaces inside it) is
    /// still the id it names, not 0.
    #[test]
    fn a_prefixed_or_spaced_title_id_is_the_id_it_names() {
        let prefixed = Title::from_manifest("<Game><TitleId>0x00001234</TitleId></Game>");
        assert_eq!(prefixed.id, 0x1234);
        assert_eq!(format!("{:08X}", prefixed.id), "00001234");

        let spaced = Title::from_manifest("<Game><TitleId>0x0000 1234</TitleId></Game>");
        assert_eq!(spaced.id, 0x1234);

        let upper = Title::from_manifest("<Game><TitleId>0X00001234</TitleId></Game>");
        assert_eq!(upper.id, 0x1234);

        // A well-formed manifest is unchanged.
        let plain = Title::from_manifest("<Game><TitleId>00001234</TitleId></Game>");
        assert_eq!(plain.id, 0x1234);

        // A body that is not hex at all still leaves the id 0.
        let junk = Title::from_manifest("<Game><TitleId>not hex</TitleId></Game>");
        assert_eq!(junk.id, 0);
    }
}

// (2026-12-11, round 4 upstream sync: upstream #3327's tests, 1c272a7d, after
// #4222's module above, both at the end of the file.)
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_manifest_storage_mb_sane_values_unchanged() {
        let manifest = "<Game><PersistentLocalStorage><SizeMB>2048</SizeMB></PersistentLocalStorage></Game>";
        let title = Title::from_manifest(manifest);
        assert_eq!(title.storage_bytes, 2048 * (1_u64 << 20));

        let empty = "<Game></Game>";
        assert_eq!(Title::from_manifest(empty).storage_bytes, 0);
    }

    #[test]
    fn from_manifest_storage_mb_overflow_saturates() {
        const MAX_ALIGNED: u64 = 18_446_744_073_708_503_040; // 0xfffffffffff00000

        // Highest non-overflowing value: (1 << 44) - 1.
        let at_limit =
            "<Game><PersistentLocalStorage><SizeMB>17592186044415</SizeMB></PersistentLocalStorage></Game>";
        assert_eq!(Title::from_manifest(at_limit).storage_bytes, MAX_ALIGNED);

        // First overflowing value: 1 << 44 (wrapping `<< 20` produced 0).
        let first_overflow =
            "<Game><PersistentLocalStorage><SizeMB>17592186044416</SizeMB></PersistentLocalStorage></Game>";
        assert_eq!(
            Title::from_manifest(first_overflow).storage_bytes,
            MAX_ALIGNED
        );

        // Value above the boundary: (1 << 44) + 1 (wrapping `<< 20` produced 1 MiB).
        let above_overflow =
            "<Game><PersistentLocalStorage><SizeMB>17592186044417</SizeMB></PersistentLocalStorage></Game>";
        assert_eq!(
            Title::from_manifest(above_overflow).storage_bytes,
            MAX_ALIGNED
        );

        // u64::MAX also saturates to the largest MiB-aligned value.
        let max_u64 =
            "<Game><PersistentLocalStorage><SizeMB>18446744073709551615</SizeMB></PersistentLocalStorage></Game>";
        assert_eq!(Title::from_manifest(max_u64).storage_bytes, MAX_ALIGNED);
    }

    /// 2026-12-22 (vodka v0.9.0, 14ba971): the manifest under another case,
    /// with a `.txt` ending, or as UTF-16 still gives the title its id.
    #[test]
    fn the_manifest_is_found_under_its_other_names_and_as_utf16() {
        let dir = std::env::temp_dir().join(format!("cmac-manifest-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let of = |id: &str| format!("<Game><TitleId>{id}</TitleId></Game>");
        let id = || manifest(&dir).map(|text| Title::from_manifest(&text).id);
        assert_eq!(id(), None, "no manifest");
        let text = dir.join("MICROSOFTGAME.Config.TXT");
        std::fs::write(&text, of("00001234")).unwrap();
        assert_eq!(id(), Some(0x1234));
        // Its own name goes first, whatever the case.
        let own = dir.join("microsoftgame.CONFIG");
        let wide: Vec<u8> = format!("\u{feff}{}", of("7952987A")).encode_utf16().flat_map(u16::to_le_bytes).collect();
        std::fs::write(&own, wide).unwrap();
        assert_eq!(id(), Some(0x7952_987A), "as UTF-16");
        std::fs::write(&own, of("00005678")).unwrap();
        assert_eq!(id(), Some(0x5678));
        // A folder of that name is no manifest.
        std::fs::remove_file(&own).unwrap();
        std::fs::create_dir(&own).unwrap();
        assert_eq!(id(), Some(0x1234));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
