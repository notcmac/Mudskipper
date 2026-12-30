//! 2026-12-30. `CMAC_SUN_ZONE_SKIP=1`, off unless set, on NVIDIA cards with this translator: the sun's soft shadows leave
//! out tiles in each distance zone by itself.
//!
//! The title sorts the screen's tiles for the filters of the sun's shadows (9991e29feaa26e3e) and leaves out those with
//! nothing to filter, but only while the filter's width is within its limit in every one of the four zones: one zone
//! past it, and no tile of the whole screen is left out. With the change a lane asks for its own zone, by the title's
//! own limit (1.4 times the width the filter is cut to). Where the outermost zone's own width is cut, all stays as the
//! title has it.
//!
//! The program itself is as long as before; what is saved is in the filters after it, which get fewer tiles. For a
//! flight with both forms by turns: `crate::pipeline::nvidia_turns`, the form `zones`.
//!
//! The words are put into the title's code before it is translated, so the translator, and with it the key of every other
//! program, stays as it is.
//!
//! Cache: PARTIAL. The program's own key takes in a mark while the switch is on ([`mark`]).

use std::sync::OnceLock;

use larp_shader::emit as theirs;
use larp_shader::{Container, FourCC, native_programs};

const SWITCH: &str = "CMAC_SUN_ZONE_SKIP";
/// The program, and the length and the key of its code as the title stores it.
const PROGRAM: u64 = 0x9991_e29f_eaa2_6e3e;
const LEN: usize = 11072;
const CODE_KEY: u64 = 0xc76d_ec7e_ee91_9276;

/// What stands at which byte of its code instead of the title's words. The second stretch is in the padding behind the
/// program's end; the first goes there and gets back.
///
/// Left out(c) = s12 || (cut[3] < 8 && scale[c] * cut[3] <= 1.4 * scale[3] * cut[c]) for a lane's zone c, s12 the title's
/// own answer for the screen. s96..s99 descriptor, s100 scale[0] then the mask of cut[3], s101 scale[2], s102 cut[3],
/// v29 scale[c], v38 cut[c].
const WORDS: [(usize, &[u32]); 2] = [
    (0x1864, &[0xBF8C_C07F, 0xBF06_800C, 0xBF82_0492, 0x7C0A_5A80]),
    (
        0x2ab8,
        &[
            0xF408_1825, 0xFA00_0180, 0x858C_807E, 0xBF8C_C07F, 0xF420_1930, 0xFA00_0090, 0xF420_1970, 0xFA00_00B0,
            0xF420_19B0, 0xFA00_006C, 0xBF8C_C07F, 0x7E3A_0264, 0x7E4C_0240, 0x7D8A_4A81, 0x023A_3A10, 0x024C_4C41,
            0x7D8A_4A82, 0x023A_3A65, 0x024C_4C42, 0x7D8A_4A83, 0x023A_3A18, 0x024C_4C66, 0x103A_3A66, 0x104C_4C18,
            0x104C_4CFF, 0x3FB3_3333, 0x7C18_4D1D, 0xBF09_FF66, 0x4100_0000, 0x85E4_807E, 0x88EA_646A, 0x878C_6A0C,
            0xBF82_FB4D,
        ],
    ),
];

fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = cmac_core::switch::on(SWITCH);
        if on {
            tracing::info!("{SWITCH}: the sun's soft shadows leave out tiles zone by zone");
        }
        on
    })
}

fn named(container: &[u8]) -> bool {
    blake3::hash(container).as_bytes().first_chunk().is_some_and(|b| u64::from_be_bytes(*b) == PROGRAM)
}

/// `code` with [`WORDS`] put in.
fn put_in(code: &mut [u8]) {
    for (from, words) in WORDS {
        for (at, word) in code[from..from + 4 * words.len()].chunks_exact_mut(4).zip(words) {
            at.copy_from_slice(&word.to_le_bytes());
        }
    }
}

/// Where `part` stands in `whole`, if it does once.
fn only_place(whole: &[u8], part: &[u8]) -> Option<usize> {
    let mut places = whole.windows(part.len().max(1)).enumerate().filter(|(_, w)| *w == part).map(|(at, _)| at);
    places.next().filter(|_| places.next().is_none())
}

/// The title's program `container` with the change in its code. The translator knows its host (`super::ready`).
pub(super) fn changed(container: &[u8]) -> Result<Vec<u8>, &'static str> {
    if !named(container) {
        return Err("only the program that sorts the tiles of the sun's shadows has this form");
    }
    // (Such a rule goes by the program's name, which is another once its bytes are.)
    if theirs::rules_for(container) != [0; 32] {
        return Err("the translator has a rule of its own for it");
    }
    let parsed = Container::parse(container).map_err(|_| "it cannot be read")?;
    let programs = parsed.part(FourCC::DXIL).and_then(|part| native_programs(part.data).ok());
    let Some([program]) = programs.as_deref() else { return Err("its code cannot be read") };
    if program.code.len() != LEN || theirs::code_key(&program.code) != CODE_KEY {
        return Err("its code is not the one the change is for");
    }
    let at = only_place(container, &program.code).ok_or("its code is not to be found in it")?;
    let mut out = container.to_vec();
    put_in(&mut out[at..at + LEN]);
    Ok(out)
}

/// The program to translate in the place of `container`, with the switch on.
pub(super) fn in_place(container: &[u8]) -> Option<Vec<u8>> {
    if !on() || !named(container) {
        return None;
    }
    changed(container).inspect_err(|why| tracing::warn!("{SWITCH}: the title's own code runs, {why}")).ok()
}

/// What the key of the program of `container` takes in: only with the switch on, and for that one program.
pub(super) fn mark(container: &[u8]) -> Option<[u8; 32]> {
    (on() && named(container)).then(|| {
        let mut f = blake3::Hasher::new();
        f.update(b"cmac: sun zones, 1");
        for (from, words) in WORDS {
            f.update(&(from as u64).to_le_bytes());
            words.iter().for_each(|w| {
                f.update(&w.to_le_bytes());
            });
        }
        *f.finalize().as_bytes()
    })
}

#[cfg(test)]
mod tests;
