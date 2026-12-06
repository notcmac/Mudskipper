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
    let notes = notes_for(vendor, vram, mapped);
    for note in &notes {
        tracing::warn!(vendor = format_args!("{vendor:#06x}"), vram_mb = vram >> 20, mapped, "{note}");
    }
    let _ = NOTES.set(notes);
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
    use super::notes_for;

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
