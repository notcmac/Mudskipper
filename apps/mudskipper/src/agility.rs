//! Microsoft's DirectX 12 Agility SDK beside the program (`MUD_AGILITY`; on
//! by default on Windows 10 since 2026-12-06, off on Windows 11; `1` turns it
//! on there too, `0` off everywhere), for Windows 10, whose own Direct3D 12
//! refuses every pipeline.
//!
//! `mudskipper.exe` exports `D3D12SDKVersion` and `D3D12SDKPath` (`.\D3D12\`;
//! `build.rs`), which Direct3D 12 reads when `d3d12.dll` is loaded. That
//! asks for the SDK's runtime only where the version is above Windows' own,
//! and an asked-for runtime that is not in the folder fails every device
//! (`D3D12_ERROR_INVALID_REDIST`), so the version is 0 by default: 0 is never
//! above Windows' own, and Windows' own runtime is used as without the export.
//! [`choose`], first thing in `main` (`d3d12.dll` is loaded late, at its first
//! use: `build.rs`), sets it to [`SDK_VERSION`] only where the switch is on
//! and `D3D12\D3D12Core.dll` is there, of that version.
//!
//! The launcher ([`prepare`]), or [`choose`] in a run started otherwise,
//! copies `agility\D3D12Core.dll` next to the program into `D3D12\` when
//! a run starts with the switch on; the launcher takes away what was put
//! there when a run starts with it off. A `D3D12\` it did not make is left
//! as it is. Nothing of the SDK is in the repository.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

/// The switch's name.
pub(crate) const SWITCH: &str = "MUD_AGILITY";
/// The Agility SDK release this is made for (1.621.0).
pub(crate) const SDK_VERSION: u32 = 621;
/// The runtime's file.
const CORE: &str = "D3D12Core.dll";
/// The folder `D3D12SDKPath` names, next to the program.
const FOLDER: &str = "D3D12";
/// Where the user puts the SDK's `D3D12Core.dll`, next to the program.
const SOURCE: &str = "agility";
/// In `D3D12\`, what the launcher put there: one name a line, and `folder`
/// where it made the folder too.
const MARK: &str = "made-by-mudskipper.txt";

/// The SDK version asked of Direct3D 12 (0: Windows' own runtime). An atomic
/// `u32` is laid out as a `u32`, and is writable where a plain `static` is not.
#[unsafe(no_mangle)]
#[allow(non_upper_case_globals)]
pub static D3D12SDKVersion: AtomicU32 = AtomicU32::new(0);

/// A pointer to the folder's name, UTF-8 with a trailing NUL, as the runtime
/// reads `D3D12SDKPath` (a `const char*`).
#[repr(transparent)]
pub struct SdkPath(*const std::ffi::c_char);
// SAFETY: points at a constant string.
unsafe impl Sync for SdkPath {}

/// `.\D3D12\`, relative to the program.
#[unsafe(no_mangle)]
#[allow(non_upper_case_globals)]
pub static D3D12SDKPath: SdkPath = SdkPath(c".\\D3D12\\".as_ptr());

/// Whether a value of `MUD_AGILITY` turns it on: `1` on; `0` or `off` off;
/// unset (or anything else) on Windows 10 only (`windows_10`).
pub(crate) fn asked_by(value: Option<&str>, windows_10: bool) -> bool {
    match value.map(str::trim) {
        Some("1") => true,
        Some("0" | "off") => false,
        _ => windows_10,
    }
}

/// Whether `MUD_AGILITY` is on in this process's environment.
pub(crate) fn asked() -> bool {
    asked_by(std::env::var(SWITCH).ok().as_deref(), windows_10())
}

/// Whether this is Windows 10 (a build below 22000, Windows 11's first), from
/// the registry's `CurrentBuildNumber`, which no compatibility shim changes.
/// Unknown: not. Read once.
#[cfg(windows)]
fn windows_10() -> bool {
    use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
    static TEN: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *TEN.get_or_init(|| {
        let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
        let (key, value) = (wide(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion"), wide("CurrentBuildNumber"));
        let mut buf = [0u16; 32];
        let mut size = std::mem::size_of_val(&buf) as u32;
        // SAFETY: NUL-ended names; `buf` holds `size` bytes.
        let status = unsafe {
            RegGetValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), value.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut size)
        };
        let text = String::from_utf16_lossy(&buf[..(size as usize / 2).min(buf.len())]);
        status == 0 && text.trim_end_matches(char::from(0)).trim().parse::<u32>().is_ok_and(|build| build < 22000)
    })
}

#[cfg(not(windows))]
fn windows_10() -> bool {
    false
}

fn here() -> Option<PathBuf> {
    std::env::current_exe().ok()?.parent().map(Path::to_path_buf)
}

/// What a run asks of Direct3D 12.
#[derive(Debug, PartialEq, Eq)]
enum Choice {
    /// Switch off: Windows' own runtime, said nothing.
    Off,
    /// The SDK's runtime.
    Sdk,
    /// Switch on, and why Windows' own runtime is used all the same.
    Inbox(&'static str),
}

fn decide(asked: bool, found: Option<Option<u32>>, d3d12_loaded: bool) -> Choice {
    match (asked, found) {
        (false, _) => Choice::Off,
        (true, None) => Choice::Inbox("D3D12\\D3D12Core.dll is not next to mudskipper.exe"),
        (true, Some(v)) if v != Some(SDK_VERSION) => Choice::Inbox("D3D12\\D3D12Core.dll is not the Agility SDK 1.621"),
        (true, Some(_)) if d3d12_loaded => Choice::Inbox("d3d12.dll was loaded before it could be asked for"),
        (true, Some(_)) => Choice::Sdk,
    }
}

/// First thing in `main`: the SDK's runtime where it is asked for and there.
#[cfg(windows)]
pub(crate) fn choose() {
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    let asked = asked();
    let found = asked.then(|| {
        let here = here()?;
        // Started without the launcher (`play.ps1`, the portable scripts):
        // the runtime copied here as the launcher does.
        if let Err(e) = prepare(&here, true) {
            tracing::warn!("{SWITCH} on: the Agility SDK runtime could not be put in the D3D12 folder: {e}");
        }
        let dll = here.join(FOLDER).join(CORE);
        std::fs::read(dll).ok().map(|bytes| exported_u32(&bytes, "D3D12SDKVersion"))
    });
    let found = found.flatten();
    let wide: Vec<u16> = "d3d12.dll\0".encode_utf16().collect();
    // SAFETY: a NUL-ended name; nothing is loaded.
    let loaded = asked && !unsafe { GetModuleHandleW(wide.as_ptr()) }.is_null();
    match decide(asked, found, loaded) {
        Choice::Off => {}
        Choice::Sdk => {
            D3D12SDKVersion.store(SDK_VERSION, Ordering::SeqCst);
            tracing::info!("{SWITCH} on: Direct3D 12 from the Agility SDK 1.{SDK_VERSION} in D3D12\\ (where Windows' own is older)");
        }
        Choice::Inbox(why) => tracing::warn!("{SWITCH} on and {why}: Windows' own Direct3D 12"),
    }
}

/// The value of a 4-byte data export of a PE image, read from its bytes (the
/// DLL is not loaded). `None` where the image or the name is not there.
fn exported_u32(image: &[u8], name: &str) -> Option<u32> {
    let u16_at = |o: usize| Some(u16::from_le_bytes(image.get(o..o + 2)?.try_into().ok()?));
    let u32_at = |o: usize| Some(u32::from_le_bytes(image.get(o..o + 4)?.try_into().ok()?));
    let pe = u32_at(0x3c)? as usize;
    if image.get(pe..pe + 4)? != b"PE\0\0" {
        return None;
    }
    let sections = u16_at(pe + 6)? as usize;
    let optional = pe + 24;
    let optional_size = u16_at(pe + 20)? as usize;
    let directories = optional + if u16_at(optional)? == 0x20b { 112 } else { 96 };
    let offset = |rva: u32| -> Option<usize> {
        (0..sections).find_map(|i| {
            let s = optional + optional_size + i * 40;
            let (size, va, raw_size, raw) = (u32_at(s + 8)?, u32_at(s + 12)?, u32_at(s + 16)?, u32_at(s + 20)?);
            (va..va.checked_add(size.max(raw_size))?).contains(&rva).then(|| (rva - va + raw) as usize)
        })
    };
    let exports = offset(u32_at(directories)?)?;
    let (functions, names, ordinals) = (u32_at(exports + 28)?, u32_at(exports + 32)?, u32_at(exports + 36)?);
    (0..u32_at(exports + 24)? as usize).find_map(|i| {
        let at = offset(u32_at(offset(names)? + 4 * i)?)?;
        let end = at + image.get(at..)?.iter().position(|&b| b == 0)?;
        if &image[at..end] != name.as_bytes() {
            return None;
        }
        let ordinal = u16_at(offset(ordinals)? + 2 * i)? as usize;
        u32_at(offset(u32_at(offset(functions)? + 4 * ordinal)?)?)
    })
}

/// What [`prepare`] did.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Prepared {
    /// Switch off and nothing of ours there.
    Nothing,
    /// The SDK's runtime copied (or already there, the same).
    Copied,
    /// Switch on, `D3D12\D3D12Core.dll` the user's own: used as it is.
    UsersOwn,
    /// Switch on, `agility\D3D12Core.dll` is not there.
    NoSource,
    /// Switch off: what the launcher had put in `D3D12\` taken away.
    Removed,
}

/// Before a run from the launcher: the SDK's runtime in `D3D12\` next to the
/// program (`here`) where `asked`, and what the launcher put there taken
/// away where not.
pub(crate) fn prepare(here: &Path, asked: bool) -> std::io::Result<Prepared> {
    let folder = here.join(FOLDER);
    let core = folder.join(CORE);
    let mark = folder.join(MARK);
    let ours = std::fs::read_to_string(&mark).ok();
    if !asked {
        let Some(ours) = ours else {
            return Ok(Prepared::Nothing);
        };
        for line in ours.lines() {
            if line == CORE {
                std::fs::remove_file(&core).or_else(gone)?;
            }
        }
        std::fs::remove_file(&mark).or_else(gone)?;
        if ours.lines().any(|l| l == "folder") {
            // Only if empty: what someone else put there stays.
            let _ = std::fs::remove_dir(&folder);
        }
        return Ok(Prepared::Removed);
    }
    if ours.is_none() && core.exists() {
        return Ok(Prepared::UsersOwn);
    }
    let source = here.join(SOURCE).join(CORE);
    let Ok(bytes) = std::fs::read(&source) else {
        return Ok(Prepared::NoSource);
    };
    let made = ours.as_deref().is_some_and(|o| o.lines().any(|l| l == "folder")) || !folder.exists();
    std::fs::create_dir_all(&folder)?;
    std::fs::write(&mark, if made { format!("{CORE}\nfolder\n") } else { format!("{CORE}\n") })?;
    if std::fs::read(&core).ok().as_deref() != Some(&bytes[..]) {
        std::fs::write(&core, &bytes)?;
    }
    Ok(Prepared::Copied)
}

/// The `D3D12Core.dll` a run with the switch on takes, next to the program
/// (`here`), as [`prepare`] goes: the `D3D12\` folder's own where the
/// launcher did not put it there, else the one in `agility\`. Read only, for
/// the launcher's Runtimes page (2026-12-10, the launcher rework).
pub(crate) fn source(here: &Path) -> PathBuf {
    let folder = here.join(FOLDER);
    let own = folder.join(CORE);
    if own.exists() && !folder.join(MARK).exists() { own } else { here.join(SOURCE).join(CORE) }
}

/// The Agility SDK version the `D3D12Core.dll` at `dll` exports, as
/// [`choose`] reads it; `None` where there is no such file or it is no
/// runtime (2026-12-10, the launcher's Runtimes page).
pub(crate) fn version_of(dll: &Path) -> Option<u32> {
    exported_u32(&std::fs::read(dll).ok()?, "D3D12SDKVersion")
}

fn gone(e: std::io::Error) -> std::io::Result<()> {
    if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn on_for_windows_10_unless_zero() {
        for ten in [false, true] {
            assert!(asked_by(Some("1"), ten));
            assert!(!asked_by(Some("0"), ten));
            assert!(!asked_by(Some("off"), ten));
            assert_eq!(asked_by(None, ten), ten);
        }
    }

    #[test]
    fn off_unless_asked_and_there() {
        assert_eq!(decide(false, Some(Some(SDK_VERSION)), false), Choice::Off);
        assert_eq!(decide(true, Some(Some(SDK_VERSION)), false), Choice::Sdk);
        assert!(matches!(decide(true, None, false), Choice::Inbox(_)));
        assert!(matches!(decide(true, Some(None), false), Choice::Inbox(_)));
        assert!(matches!(decide(true, Some(Some(616)), false), Choice::Inbox(_)));
        assert!(matches!(decide(true, Some(Some(SDK_VERSION)), true), Choice::Inbox(_)));
    }

    #[test]
    fn the_export_is_zero_until_chosen() {
        assert_eq!(D3D12SDKVersion.load(Ordering::SeqCst), 0);
        // SAFETY: points at the constant name.
        let path = unsafe { std::ffi::CStr::from_ptr(D3D12SDKPath.0) };
        assert_eq!(path.to_bytes(), b".\\D3D12\\");
    }

    /// A PE32+ image of one section holding an export directory with
    /// `D3D12SDKVersion` = `value` and one other name.
    fn image(value: u32) -> Vec<u8> {
        let mut b = vec![0u8; 0x400];
        let put32 = |b: &mut Vec<u8>, o: usize, v: u32| b[o..o + 4].copy_from_slice(&v.to_le_bytes());
        let put16 = |b: &mut Vec<u8>, o: usize, v: u16| b[o..o + 2].copy_from_slice(&v.to_le_bytes());
        put32(&mut b, 0x3c, 0x40);
        b[0x40..0x44].copy_from_slice(b"PE\0\0");
        put16(&mut b, 0x46, 1); // sections
        put16(&mut b, 0x54, 240); // optional header size
        put16(&mut b, 0x58, 0x20b);
        let section = 0x58 + 240;
        let (va, raw) = (0x1000u32, 0x200u32);
        put32(&mut b, section + 8, 0x200);
        put32(&mut b, section + 12, va);
        put32(&mut b, section + 16, 0x200);
        put32(&mut b, section + 20, raw);
        put32(&mut b, 0x58 + 112, va); // export directory
        let e = raw as usize;
        put32(&mut b, e + 24, 2); // names
        put32(&mut b, e + 28, va + 0x40); // functions
        put32(&mut b, e + 32, va + 0x50); // names
        put32(&mut b, e + 36, va + 0x60); // ordinals
        put32(&mut b, e + 0x40, va + 0x100);
        put32(&mut b, e + 0x44, va + 0x110);
        put32(&mut b, e + 0x50, va + 0x80);
        put32(&mut b, e + 0x54, va + 0x90);
        put16(&mut b, e + 0x60, 1);
        put16(&mut b, e + 0x62, 0);
        b[e + 0x80..e + 0x80 + 13].copy_from_slice(b"D3D12SDKPath\0");
        b[e + 0x90..e + 0x90 + 16].copy_from_slice(b"D3D12SDKVersion\0");
        // Through the ordinals: the second name is the first function.
        put32(&mut b, e + 0x100, value);
        put32(&mut b, e + 0x110, 0xdead);
        b
    }

    #[test]
    fn reads_the_dlls_version_from_its_bytes() {
        assert_eq!(exported_u32(&image(SDK_VERSION), "D3D12SDKVersion"), Some(SDK_VERSION));
        assert_eq!(exported_u32(&image(SDK_VERSION), "D3D12SDKPath"), Some(0xdead));
        assert_eq!(exported_u32(&image(SDK_VERSION), "Other"), None);
        assert_eq!(exported_u32(b"MZ not a PE", "D3D12SDKVersion"), None);
        assert_eq!(exported_u32(&image(1)[..0x250], "D3D12SDKVersion"), None);
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mudskipper-agility-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn copies_when_asked_and_takes_away_only_its_own() {
        let here = scratch("own");
        assert_eq!(prepare(&here, true).unwrap(), Prepared::NoSource);
        assert!(!here.join(FOLDER).exists());
        std::fs::create_dir_all(here.join(SOURCE)).unwrap();
        std::fs::write(here.join(SOURCE).join(CORE), b"runtime").unwrap();
        assert_eq!(prepare(&here, true).unwrap(), Prepared::Copied);
        assert_eq!(std::fs::read(here.join(FOLDER).join(CORE)).unwrap(), b"runtime");
        assert_eq!(prepare(&here, true).unwrap(), Prepared::Copied);
        assert_eq!(prepare(&here, false).unwrap(), Prepared::Removed);
        assert!(!here.join(FOLDER).exists());
        assert_eq!(prepare(&here, false).unwrap(), Prepared::Nothing);
        let _ = std::fs::remove_dir_all(&here);
    }

    #[test]
    fn leaves_a_folder_it_did_not_make() {
        let here = scratch("users");
        std::fs::create_dir_all(here.join(FOLDER)).unwrap();
        std::fs::write(here.join(FOLDER).join(CORE), b"theirs").unwrap();
        std::fs::create_dir_all(here.join(SOURCE)).unwrap();
        std::fs::write(here.join(SOURCE).join(CORE), b"runtime").unwrap();
        assert_eq!(prepare(&here, true).unwrap(), Prepared::UsersOwn);
        assert_eq!(prepare(&here, false).unwrap(), Prepared::Nothing);
        assert_eq!(std::fs::read(here.join(FOLDER).join(CORE)).unwrap(), b"theirs");
        // A folder that was there without the runtime: the runtime is taken
        // away again, the folder and what else is in it stay.
        std::fs::remove_file(here.join(FOLDER).join(CORE)).unwrap();
        std::fs::write(here.join(FOLDER).join("notes.txt"), b"x").unwrap();
        assert_eq!(prepare(&here, true).unwrap(), Prepared::Copied);
        assert_eq!(prepare(&here, false).unwrap(), Prepared::Removed);
        assert!(here.join(FOLDER).join("notes.txt").exists());
        assert!(!here.join(FOLDER).join(CORE).exists());
        let _ = std::fs::remove_dir_all(&here);
    }
}
