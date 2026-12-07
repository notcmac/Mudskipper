//! The start-up advisor (`MUD_NO_ADVISOR=1` silences it): memory that runs
//! below its rated speed, said once when Mudskipper starts the game.
//!
//! The master plan's G3, added 2026-12-06 as the twin of larp's advisor
//! (`nvidia\larp\apps\larp\src\advisor.rs`, `LARP_NO_ADVISOR`, GPL-3.0 as
//! this): its second check, the memory's speed against what its modules are
//! rated for, read from the firmware's SMBIOS tables (type 17, memory
//! devices). Memory left at its fallback speed (XMP or EXPO off in the
//! firmware: 2,133 or 4,800 MT/s for modules rated 3,600 or 6,000) slows the
//! translator, the pipeline compiles and the title's own threads alike.
//! Larp's first check, the NVIDIA driver's shader heap, is larp's own: an
//! NVIDIA card plays larp. Read-only, well under a millisecond, no
//! administrator rights; a message only, so it is on as larp's is (nothing
//! to A/B). The launcher's `doctor` and its checks before play
//! (`MUD_PREPLAY_SYSTEM=1`) say the same for both engines
//! (`launcher::doctor::ram_speed`).

/// The memory's configured and rated speed in MT/s, where a populated module
/// runs more than 200 below what it is rated for (the slowest such one);
/// `None` otherwise or where the firmware does not say.
#[cfg(windows)]
pub(crate) fn ram_below_rated() -> Option<(u16, u16)> {
    const RSMB: u32 = u32::from_be_bytes(*b"RSMB");
    unsafe extern "system" {
        fn GetSystemFirmwareTable(provider: u32, id: u32, buffer: *mut u8, size: u32) -> u32;
    }
    // SAFETY: a size query (no buffer), then a buffer of that size.
    let size = unsafe { GetSystemFirmwareTable(RSMB, 0, std::ptr::null_mut(), 0) };
    if !(16..=4 << 20).contains(&size) {
        return None;
    }
    let mut buffer = vec![0u8; size as usize];
    // SAFETY: as above.
    let got = unsafe { GetSystemFirmwareTable(RSMB, 0, buffer.as_mut_ptr(), size) };
    if got < 16 || got > size {
        return None;
    }
    // The raw SMBIOS data's header is 8 bytes; the tables follow.
    below_rated(&buffer[8..got as usize])
}

/// [`ram_below_rated`] of the SMBIOS tables `data`.
fn below_rated(data: &[u8]) -> Option<(u16, u16)> {
    let word = |at: usize| u16::from_le_bytes([data[at], data[at + 1]]);
    let mut i = 0usize;
    let mut worst: Option<(u16, u16)> = None;
    while i + 4 <= data.len() {
        let (kind, len) = (data[i], data[i + 1] as usize);
        if len < 4 || i + len > data.len() {
            break;
        }
        // Type 17, a memory device: its size at 0x0C (0: an empty slot), its
        // rated speed at 0x15, its configured speed at 0x20 (SMBIOS 2.7 on).
        if kind == 17 && len >= 0x22 {
            let (size, rated, configured) = (word(i + 0x0C), word(i + 0x15), word(i + 0x20));
            if size != 0 && (2400..20000).contains(&rated) && configured >= 1600 && configured + 200 < rated {
                worst = Some(match worst {
                    Some((c, r)) if c <= configured => (c, r),
                    _ => (configured, rated),
                });
            }
        }
        // Past the formatted part and its strings, which end in two NULs.
        let mut j = i + len;
        while j + 1 < data.len() {
            if data[j] == 0 && data[j + 1] == 0 {
                j += 2;
                break;
            }
            j += 1;
        }
        i = j;
    }
    worst
}

/// What the advisor says of `speed` ([`ram_below_rated`]), if anything.
pub(crate) fn ram_text(speed: Option<(u16, u16)>) -> Option<String> {
    let (configured, rated) = speed?;
    Some(format!(
        "The PC's memory runs at {configured} MT/s, below the {rated} MT/s it is rated for: XMP or EXPO is off in the \
         firmware (BIOS) settings. Turning it on there makes the game, its shader translation and its pipeline \
         compiles faster."
    ))
}

/// Says what was found, once, at the start of a run (`MUD_NO_ADVISOR=1`:
/// nothing).
#[cfg(windows)]
pub(crate) fn check() {
    if std::env::var("MUD_NO_ADVISOR").is_ok_and(|v| v.trim() == "1") {
        return;
    }
    if let Some(text) = ram_text(ram_below_rated()) {
        tracing::warn!("advisor (MUD_NO_ADVISOR=1: silent): {text}");
        eprintln!("{text}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A type 17 entry of `len` bytes for a module of `size` MB rated
    /// `rated` and set to `configured`, with one string after it.
    fn module(size: u16, rated: u16, configured: u16) -> Vec<u8> {
        let mut e = vec![0u8; 0x28];
        e[0] = 17;
        e[1] = 0x28;
        e[0x0C..0x0E].copy_from_slice(&size.to_le_bytes());
        e[0x15..0x17].copy_from_slice(&rated.to_le_bytes());
        e[0x20..0x22].copy_from_slice(&configured.to_le_bytes());
        e.extend(b"DIMM 0\0\0");
        e
    }

    #[test]
    fn memory_below_its_rated_speed_is_found() {
        // Two modules rated 6,000 left at 4,800 (EXPO off), after a type 0 entry.
        let mut tables = vec![0, 4, 0, 0, b'X', 0, 0];
        tables.extend(module(16384, 6000, 4800));
        tables.extend(module(16384, 6000, 4800));
        assert_eq!(below_rated(&tables), Some((4800, 6000)));
        // The slowest of two.
        let mut mixed = module(8192, 3600, 3000);
        mixed.extend(module(8192, 3600, 2133));
        assert_eq!(below_rated(&mixed), Some((2133, 3600)));
        // At its rated speed, within 200, an empty slot, or nothing known: nothing.
        assert_eq!(below_rated(&module(16384, 6000, 6000)), None);
        assert_eq!(below_rated(&module(16384, 3200, 3100)), None);
        assert_eq!(below_rated(&module(0, 6000, 4800)), None);
        assert_eq!(below_rated(&module(16384, 0, 0)), None);
        assert_eq!(below_rated(&[]), None);
        assert_eq!(below_rated(&[17, 2, 0]), None);
        // The text names both speeds.
        let text = ram_text(Some((4800, 6000))).unwrap();
        assert!(text.contains("4800 MT/s") && text.contains("6000 MT/s"), "{text}");
        assert_eq!(ram_text(None), None);
    }
}
