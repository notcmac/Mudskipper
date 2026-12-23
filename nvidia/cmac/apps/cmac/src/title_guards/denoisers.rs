//! `CMAC_TITLE_DENOISERS=reflections` or `=0`: the title's own reflection
//! filters, or those and the histories of reflections and global illumination,
//! taken out, to look at what a denoiser of ours gets. Off unless asked: without
//! them car windows show red blotches and a scene of reflections costs more.
//!
//! From vodka (skuza-oss/vodka, GPL-3.0-or-later) v0.9.0 `apps/larp/src/run.rs`
//! (`apply_denoiser_patches`) and `crates/larp-game/src/lib.rs`, 2026-12-22.
//!
//! The ray reconstruction work (`cmac_hle` `rrtitle`) has three of these places
//! too and compares them first, as this does: whichever comes second leaves the
//! place alone and says so.

struct CodePatch {
    name: &'static str,
    rva: usize,
    expect: &'static [u8],
    write: &'static [u8],
}

/// The spatial filters of reflections.
const FILTERS: &[CodePatch] = &[
    CodePatch {
        name: "reflections: spatial filter off",
        rva: 0x15e_b674,
        expect: &[0x0f, 0x97, 0x05, 0xdd, 0x28, 0x56, 0x05],
        write: &[0xc6, 0x05, 0xdd, 0x28, 0x56, 0x05, 0x00],
    },
    CodePatch {
        name: "reflections: blur count 0",
        rva: 0x1ee_d726,
        expect: &[0x8b, 0x8d, 0x38, 0x01, 0x00, 0x00],
        write: &[0x31, 0xc9, 0x0f, 0x1f, 0x40, 0x00],
    },
];

/// The histories of reflections and global illumination.
const HISTORIES: &[CodePatch] = &[
    CodePatch {
        name: "reflections: history length 1",
        rva: 0x358_e470,
        expect: &[0x8b, 0x0d, 0xd6, 0xfa, 0x5b, 0x03],
        write: &[0xb9, 0x01, 0x00, 0x00, 0x00, 0x90],
    },
    CodePatch {
        name: "reflections: history length 1 (second)",
        rva: 0x358_e486,
        expect: &[0x8b, 0x35, 0xc4, 0xfa, 0x5b, 0x03],
        write: &[0xbe, 0x01, 0x00, 0x00, 0x00, 0x90],
    },
    CodePatch {
        name: "reflections: camera cut each frame",
        rva: 0x22_af09,
        expect: &[0x0f, 0x84, 0x03, 0x01, 0x00, 0x00],
        write: &[0x66, 0x0f, 0x1f, 0x44, 0x00, 0x00],
    },
    CodePatch {
        name: "GI: camera cut each frame",
        rva: 0x22_a3e9,
        expect: &[0x0f, 0x44, 0xd1],
        write: &[0x0f, 0x1f, 0x00],
    },
];

/// The lists `value` takes out.
fn asked(value: &str) -> &'static [&'static [CodePatch]] {
    if value == "0" {
        &[FILTERS, HISTORIES]
    } else if value.eq_ignore_ascii_case("reflections") {
        &[FILTERS]
    } else {
        &[]
    }
}

/// Takes out what `value` asks for in the title image at `base`. Call before
/// the title runs.
pub(super) fn install(hash: &str, base: usize, value: &str) {
    let lists = asked(value);
    if lists.is_empty() {
        return;
    }
    if !super::WATCHDOG_BUILD.eq_ignore_ascii_case(hash) {
        tracing::warn!("CMAC_TITLE_DENOISERS={value}: not for this build");
        return;
    }
    let mut patched = 0usize;
    for p in lists.iter().copied().flatten() {
        // SAFETY: the known image, its bytes compared by the call, before title threads start.
        match unsafe { cmac_loader::patch(base + p.rva, p.expect, p.write) } {
            Ok(()) => patched += 1,
            Err(e) => {
                tracing::warn!(patch = p.name, rva = format_args!("{:#x}", p.rva), "CMAC_TITLE_DENOISERS={value}: skipped: {e}");
            }
        }
    }
    tracing::info!("CMAC_TITLE_DENOISERS={value}: {patched} places of the title's denoisers taken out");
}

/// The places changed, and how many bytes at each.
#[cfg(test)]
pub(super) fn places() -> impl Iterator<Item = (usize, usize)> {
    FILTERS.iter().chain(HISTORIES).map(|p| (p.rva, p.expect.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patches_match_lengths() {
        for p in FILTERS.iter().chain(HISTORIES) {
            assert!(!p.write.is_empty(), "{}", p.name);
            assert_eq!(p.expect.len(), p.write.len(), "{}", p.name);
        }
    }

    #[test]
    fn the_denoisers_stay_unless_the_switch_asks() {
        for value in ["", "1", "on", "off", "all"] {
            assert!(asked(value).is_empty(), "{value}");
        }
        assert_eq!(asked("Reflections").len(), 1);
        assert_eq!(asked("0").len(), 2);
    }
}
