//! What the card the run found means for it, said once at the start: in the
//! log, and on screen for its first [`SHOWN`] seconds where there is
//! anything to say. Read once when the host device is made; on a card with
//! nothing to say (an AMD card of 12 GB or more with card memory the CPU
//! writes) there are no notes and nothing is drawn.
//!
//! Aimed at: AMD RDNA cards, and NVIDIA RTX cards of 12 GB or more. The
//! CPU needs nothing here: the console's instructions a PC's CPU lacks are
//! stepped over whatever its maker (`mudskipper-loader`'s `console_insn`).

use std::sync::OnceLock;
use std::time::Instant;

/// Seconds the notes stay on screen.
const SHOWN: f32 = 30.0;

/// The least video memory a card is aimed at, in MiB: 12 GB cards report a
/// little under 12,288.
const LEAST_MB: u64 = 11_800;

static NOTES: OnceLock<Vec<String>> = OnceLock::new();
static FIRST_DRAWN: OnceLock<Instant> = OnceLock::new();

/// What `vendor` (PCI vendor id), `vram` (bytes of the card's own memory)
/// and `mapped` (card memory the CPU writes directly: D3D12 GPU upload heaps,
/// which need Resizable BAR) mean for the run, in plain words.
pub(crate) fn notes_for(vendor: u32, vram: u64, mapped: bool) -> Vec<String> {
    let mut notes = Vec::new();
    match vendor {
        0x1002 => {}
        0x10de => notes.push(
            "NVIDIA card: new to Mudskipper and untested. DLSS (with NVIDIA's Streamline files) or FSR 3.1 work on it, FSR 4 does not."
                .to_owned(),
        ),
        0x8086 => notes.push("Intel card: not supported. The game may not draw right or at all.".to_owned()),
        _ => notes.push(format!("Unknown card maker ({vendor:#06x}): not supported.")),
    }
    let mb = vram >> 20;
    if mb < LEAST_MB {
        notes.push(format!(
            "{:.1} GB of video memory: Mudskipper needs 12 GB or more. Expect stutters and low frame rates.",
            mb as f64 / 1024.0
        ));
    }
    if !mapped {
        notes.push(
            "The CPU cannot write the card's memory directly: turn on Resizable BAR (Smart Access Memory) \
             in the BIOS, and update the graphics driver and Windows. Slower without it."
                .to_owned(),
        );
    }
    notes
}

/// The maker (PCI vendor id) and name of the PC's card of the most memory
/// (as `crate::fit`'s amounts go by), asked without a device: the
/// launcher picks the upscaler for it.
#[cfg(windows)]
pub fn pc_card() -> Option<(u32, String)> {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_CREATE_FACTORY_FLAGS, IDXGIFactory4};
    // SAFETY: plain DXGI calls on a factory of our own.
    unsafe {
        let factory = CreateDXGIFactory2::<IDXGIFactory4>(DXGI_CREATE_FACTORY_FLAGS(0)).ok()?;
        (0..)
            .map_while(|i| factory.EnumAdapters1(i).ok())
            .filter_map(|adapter| adapter.GetDesc1().ok())
            .filter(|desc| desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 == 0)
            .max_by_key(|desc| desc.DedicatedVideoMemory)
            .map(|desc| (desc.VendorId, String::from_utf16_lossy(&desc.Description).trim_end_matches('\0').to_owned()))
    }
}

/// Records the notes for the card the host device runs on, and logs them.
pub(crate) fn check(vendor: u32, vram: u64, mapped: bool) {
    let mut notes = notes_for(vendor, vram, mapped);
    if let Some(note) = ram_note() {
        notes.push(note);
    }
    for note in &notes {
        tracing::warn!(vendor = format_args!("{vendor:#06x}"), vram_mb = vram >> 20, mapped, "{note}");
    }
    let _ = NOTES.set(notes);
}

/// The RAM's note (`MUD_RAM_NOTE=0` leaves it out; from larp's start-up
/// advisor, `apps/larp/src/advisor.rs`, cnf-amd 2026.12.05-amd-4.2): the
/// memory running below the speed its modules report, as when XMP or EXPO
/// is off in the BIOS. Read from the firmware's SMBIOS tables, once, in
/// well under a millisecond, without rights.
fn ram_note() -> Option<String> {
    if std::env::var_os("MUD_RAM_NOTE").is_some_and(|v| v == "0") {
        return None;
    }
    let (configured, rated) = ram_below_rated(&smbios()?)?;
    Some(format!(
        "The RAM runs at {configured} MT/s, below the {rated} MT/s its modules are rated for: turn on XMP or EXPO in the BIOS.          The game leans on the RAM's speed: slower without it."
    ))
}

/// The firmware's SMBIOS tables (`GetSystemFirmwareTable('RSMB')`), past
/// their 8-byte header.
#[cfg(windows)]
fn smbios() -> Option<Vec<u8>> {
    use windows_sys::Win32::System::SystemInformation::GetSystemFirmwareTable;
    const RSMB: u32 = u32::from_be_bytes(*b"RSMB");
    // SAFETY: asks for the size, then fills a buffer of that size.
    let size = unsafe { GetSystemFirmwareTable(RSMB, 0, std::ptr::null_mut(), 0) };
    if !(16..=4 << 20).contains(&size) {
        return None;
    }
    let mut buf = vec![0u8; size as usize];
    // SAFETY: as above.
    let got = unsafe { GetSystemFirmwareTable(RSMB, 0, buf.as_mut_ptr().cast(), size) };
    (got >= 16 && got <= size).then(|| buf[8..got as usize].to_vec())
}

#[cfg(not(windows))]
fn smbios() -> Option<Vec<u8>> {
    None
}

/// Of the memory devices (SMBIOS type 17) in `tables`, the slowest that runs
/// more than 200 MT/s below its rated speed: (configured, rated).
fn ram_below_rated(tables: &[u8]) -> Option<(u16, u16)> {
    let word = |at: usize| u16::from_le_bytes([tables[at], tables[at + 1]]);
    let mut i = 0;
    let mut worst: Option<(u16, u16)> = None;
    while i + 4 <= tables.len() {
        let (kind, len) = (tables[i], usize::from(tables[i + 1]));
        if len < 4 || i + len > tables.len() {
            break;
        }
        // Size at 0x0C (0: an empty slot), speed at 0x15, configured speed
        // at 0x20 (SMBIOS 2.7 and later).
        if kind == 17 && len >= 0x22 {
            let (size, rated, configured) = (word(i + 0x0C), word(i + 0x15), word(i + 0x20));
            if size != 0 && (2400..20_000).contains(&rated) && configured >= 1600 && configured + 200 < rated {
                worst = Some(match worst {
                    Some((c, r)) if c <= configured => (c, r),
                    _ => (configured, rated),
                });
            }
        }
        // Past the strings, which end with two zero bytes.
        let mut j = i + len;
        while j + 1 < tables.len() {
            if tables[j] == 0 && tables[j + 1] == 0 {
                j += 2;
                break;
            }
            j += 1;
        }
        if j <= i + len && j + 1 >= tables.len() {
            break;
        }
        i = j;
    }
    worst
}

/// The notes to draw this frame and their opacity, while they are shown;
/// `None` where there are none (or their time is over).
pub(crate) fn shown() -> Option<(&'static [String], f32)> {
    let notes = NOTES.get().filter(|n| !n.is_empty())?;
    let since = FIRST_DRAWN.get_or_init(Instant::now).elapsed().as_secs_f32();
    (since < SHOWN).then(|| (notes.as_slice(), (SHOWN - since).min(1.0)))
}

#[cfg(test)]
mod tests {
    use super::{notes_for, ram_below_rated};

    /// A type 17 structure of 0x22 bytes and no strings.
    fn dimm(size: u16, rated: u16, configured: u16) -> Vec<u8> {
        let mut t = vec![0u8; 0x22];
        t[0] = 17;
        t[1] = 0x22;
        t[0x0C..0x0E].copy_from_slice(&size.to_le_bytes());
        t[0x15..0x17].copy_from_slice(&rated.to_le_bytes());
        t[0x20..0x22].copy_from_slice(&configured.to_le_bytes());
        t.extend([0, 0]);
        t
    }

    #[test]
    fn ram_below_its_rating_is_found() {
        let at_speed = [dimm(16384, 6000, 6000), dimm(16384, 6000, 6000)].concat();
        assert_eq!(ram_below_rated(&at_speed), None);
        let slow = [dimm(16384, 6000, 4800), dimm(0, 6000, 2133), dimm(16384, 6000, 5200)].concat();
        assert_eq!(ram_below_rated(&slow), Some((4800, 6000)));
        assert_eq!(ram_below_rated(&[1, 2, 3]), None);
    }

    #[test]
    fn a_big_amd_card_with_mapped_memory_has_nothing_to_say() {
        assert!(notes_for(0x1002, 24 << 30, true).is_empty());
        assert!(notes_for(0x1002, 12_272 << 20, true).is_empty());
    }

    #[test]
    fn others_are_told_what_they_lack() {
        assert_eq!(notes_for(0x10de, 12 << 30, true).len(), 1);
        assert_eq!(notes_for(0x10de, 8 << 30, true).len(), 2);
        assert_eq!(notes_for(0x1002, 16 << 30, false).len(), 1);
        assert_eq!(notes_for(0x8086, 16 << 30, true).len(), 1);
    }
}
