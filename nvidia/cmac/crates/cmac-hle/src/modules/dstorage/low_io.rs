//! Bulk reads of the storage workers at Windows' low I/O priority, so that the title's own small
//! reads, which a frame can wait for, go first on the drive.
//!
//! `CMAC_DSTORAGE_LOW_IO_PRIO` (on unless `0` or `off`; never under Wine, as in the source). It is
//! set once on each handle the workers read through; the file's own handle keeps the normal
//! priority. A drive or driver that refuses it is read as before (said once).
//!
//! Credits. Ported from LARP More Better v0.8.1 (commit 82a3657, GPL-3.0-or-later),
//! `crates/larp-hle/src/modules/dstorage.rs` (`low_io_priority`, `hint_bulk_reader`,
//! `set_low_io_priority`), with its default; its totals at exit are left out. 2026-12-22.
use std::os::windows::io::AsRawHandle;
use std::sync::{Once, OnceLock};

use windows_sys::Win32::Storage::FileSystem::{
    FILE_IO_PRIORITY_HINT_INFO, FileIoPriorityHintInfo, IoPriorityHintLow, SetFileInformationByHandle,
};

/// Whether this runs under Wine (ntdll exports `wine_get_version`), as `cmac_gpu::host::on_wine`.
fn on_wine() -> bool {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
    // SAFETY: plain lookups in ntdll, always loaded; both names end in NUL.
    unsafe {
        let ntdll = GetModuleHandleA(c"ntdll.dll".as_ptr().cast());
        !ntdll.is_null() && GetProcAddress(ntdll, c"wine_get_version".as_ptr().cast()).is_some()
    }
}

/// The source's `low_io_priority`: not under Wine (the first port left that out; review,
/// 2026-12-22), and on unless the switch says `0` or `off`.
fn wanted(value: Option<&str>, wine: bool) -> bool {
    !wine
        && value.is_none_or(|v| {
            let v = v.trim();
            v != "0" && !v.eq_ignore_ascii_case("off")
        })
}

/// The call wants the four bytes at an address of eight.
#[repr(C, align(8))]
struct Aligned(FILE_IO_PRIORITY_HINT_INFO);

fn set_low(reader: &std::fs::File) -> std::io::Result<()> {
    let hint = Aligned(FILE_IO_PRIORITY_HINT_INFO { PriorityHint: IoPriorityHintLow });
    // SAFETY: the reader and the aligned input live through this call.
    let ok = unsafe {
        SetFileInformationByHandle(
            reader.as_raw_handle(),
            FileIoPriorityHintInfo,
            (&raw const hint.0).cast(),
            size_of::<FILE_IO_PRIORITY_HINT_INFO>() as u32,
        )
    };
    if ok == 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }
}

/// A handle just opened for the workers' bulk reads.
pub(super) fn bulk_reader(reader: &std::fs::File) {
    static ON: OnceLock<bool> = OnceLock::new();
    let on = *ON.get_or_init(|| wanted(std::env::var("CMAC_DSTORAGE_LOW_IO_PRIO").ok().as_deref(), on_wine()));
    if !on {
        return;
    }
    let result = set_low(reader);
    static FIRST: Once = Once::new();
    FIRST.call_once(|| match &result {
        Ok(()) => tracing::info!("dstorage: bulk reads at low I/O priority (CMAC_DSTORAGE_LOW_IO_PRIO)"),
        Err(error) => tracing::warn!(%error, "dstorage: low I/O priority refused; bulk reads at the normal one"),
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn low_unless_switched_off() {
        assert!(wanted(None, false) && wanted(Some("1"), false) && wanted(Some(""), false));
        assert!(!wanted(Some("0"), false) && !wanted(Some(" OFF "), false));
    }

    /// The source's own cases (`bulk_priority_defaults_on_only_on_native_windows`): never under
    /// Wine, whatever the switch says.
    #[test]
    fn never_under_wine() {
        for value in [None, Some("1"), Some("on"), Some(""), Some("0")] {
            assert!(!wanted(value, true), "{value:?}");
        }
        // The lookup itself runs (its answer is the machine's).
        let _ = on_wine();
    }

    #[test]
    fn a_file_with_low_priority_still_reads() {
        use std::io::Read;
        let path = std::env::temp_dir().join(format!("cmac-low-io-{}", std::process::id()));
        std::fs::write(&path, b"bulk").unwrap();
        let mut file = std::fs::File::open(&path).unwrap();
        // A file system may refuse it; the read has to work either way.
        let _ = set_low(&file);
        let mut text = String::new();
        file.read_to_string(&mut text).unwrap();
        assert_eq!(text, "bulk");
        drop(file);
        let _ = std::fs::remove_file(&path);
    }
}
