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
//! program, stays as it is. The container holds that code packed, so it is unpacked, changed and packed anew
//! ([`with_code`]).
//!
//! Cache: PARTIAL. The program's own key takes in a mark while the switch is on ([`mark`]).

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, OnceLock};

use larp_shader::emit as theirs;
use larp_shader::{Container, FourCC, native_programs};
use windows::core::Interface;

use crate::pipeline::{Shader, host::HostPipeline};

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
            tracing::info!("{SWITCH}: asked for, the sun's soft shadows are to leave out tiles zone by zone");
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

/// Where a part's list of blobs stands: a mark, their number and a dword, then the kind, the place and the size of each
/// (`larp_shader`'s `native.rs`).
const LIST: usize = 0x18;
/// The kind of blob that holds the title's code.
const CODE: u32 = 0x0d;
/// What stands before such a blob's packed bytes: a mark and a version, the packed and the unpacked size.
const BLOB_HEAD: usize = 0x18;

fn dword(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at.checked_add(4)?)?.try_into().ok()?))
}

/// `container` with what `change` makes of its unpacked code. The new blob stands at the end of its part, and the part's
/// list names it in the old one's place. (The container's digest stays the old one: no translator reads it.)
fn with_code(container: &[u8], change: impl FnOnce(&mut [u8]) -> Option<()>) -> Option<Vec<u8>> {
    let parsed = Container::parse(container).ok()?;
    let part = parsed.part(FourCC::DXIL)?;
    let count = dword(part.data, LIST + 4)? as usize;
    let mut entries = (0..count).map(|n| LIST + 12 + 12 * n).filter(|&at| dword(part.data, at) == Some(CODE));
    let (Some(entry), None) = (entries.next(), entries.next()) else { return None };
    let from = dword(part.data, entry + 4)? as usize;
    let blob = part.data.get(from..from.checked_add(dword(part.data, entry + 8)? as usize)?)?;

    let mut code = vec![0; dword(blob, 16)? as usize];
    let mut unpack = zlib_rs::Inflate::new(true, 15);
    unpack.decompress(blob.get(BLOB_HEAD..)?, &mut code, zlib_rs::InflateFlush::Finish).ok()?;
    if unpack.total_out() != code.len() as u64 {
        return None;
    }
    change(&mut code)?;
    // (More room than code that does not pack at all needs.)
    let mut packed = vec![0; code.len() + code.len() / 100 + 64];
    let mut pack = zlib_rs::Deflate::new(9, true, 15);
    if pack.compress(&code, &mut packed, zlib_rs::DeflateFlush::Finish).ok()? != zlib_rs::Status::StreamEnd {
        return None;
    }
    packed.truncate(pack.total_out() as usize);

    let mut new = blob[..BLOB_HEAD].to_vec();
    new[8..16].copy_from_slice(&(packed.len() as u64).to_le_bytes());
    new.extend(packed);
    let size = new.len() as u32;
    new.resize(new.len().next_multiple_of(4), 0);

    let data = part.offset + 8;
    let end = data + part.data.len();
    let mut out = [&container[..end], &new, &container[end..]].concat();
    let mut put = |at: usize, value: u32| out[at..at + 4].copy_from_slice(&value.to_le_bytes());
    put(data + entry + 4, part.data.len() as u32);
    put(data + entry + 8, size);
    put(part.offset + 4, (part.data.len() + new.len()) as u32);
    put(0x18, (parsed.size + new.len()) as u32);
    for (n, other) in parsed.parts.iter().enumerate().filter(|(_, other)| other.offset > part.offset) {
        put(0x20 + 4 * n, (other.offset + new.len()) as u32);
    }
    Some(out)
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
    let read = |container: &[u8]| {
        let parsed = Container::parse(container).ok()?;
        native_programs(parsed.part(FourCC::DXIL)?.data).ok()
    };
    let mut wanted = read(container).ok_or("its code cannot be read")?;
    let [program] = wanted.as_mut_slice() else { return Err("it has not one program") };
    if program.code.len() != LEN || theirs::code_key(&program.code) != CODE_KEY {
        return Err("its code is not the one the change is for");
    }
    let out = with_code(container, |code| {
        let at = only_place(code, &program.code)?;
        put_in(&mut code[at..at + LEN]);
        Some(())
    });
    let out = out.ok_or("its code is not to be found in it")?;
    put_in(&mut program.code);
    // What the translator will read: the title's program with these words, and nothing else of it another.
    if read(&out).as_ref() != Some(&wanted) {
        return Err("the changed code does not read back");
    }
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
/// (2: the entries kept under 1 are the title's own program, the change never got into it.)
pub(super) fn mark(container: &[u8]) -> Option<[u8; 32]> {
    (on() && named(container)).then(|| {
        let mut f = blake3::Hasher::new();
        f.update(b"cmac: sun zones, 2");
        for (from, words) in WORDS {
            f.update(&(from as u64).to_le_bytes());
            words.iter().for_each(|w| {
                f.update(&w.to_le_bytes());
            });
        }
        *f.finalize().as_bytes()
    })
}

/// The pipeline of the program that was made last and not dispatched yet, and whether it is the changed program's.
static MADE: AtomicUsize = AtomicUsize::new(0);
static CHANGED: AtomicBool = AtomicBool::new(false);

/// The publish hook (`make.rs`): nothing without the switch, and for any pipeline but the program's.
pub(crate) fn made(p: &HostPipeline, shaders: &[Arc<Shader>]) {
    let [shader] = shaders else { return };
    if !on() || u64::from_str_radix(&shader.hash, 16) != Ok(PROGRAM) {
        return;
    }
    let wanted = shader.with_container(|c| {
        let changed = changed(c).ok()?;
        super::translate(&changed, false, super::keeps_unpromoted(c), Default::default()).ok()
    });
    let wanted = wanted.flatten().map(|t| t.dxil);
    CHANGED.store(wanted.is_some() && shader.dxil_bytes_for(false, false).map(|d| d.to_vec()) == wanted, Relaxed);
    MADE.store(p.pso.as_raw() as usize, Relaxed);
}

/// A dispatch runs `p`: says once a pipeline which program the tiles are sorted by. One load of a flag otherwise.
#[inline(always)]
pub(crate) fn runs(p: &HostPipeline) {
    let made = MADE.load(Relaxed);
    if made != 0 && made == p.pso.as_raw() as usize {
        say_runs();
    }
}

#[cold]
#[inline(never)]
fn say_runs() {
    if MADE.swap(0, Relaxed) == 0 {
        return;
    }
    let frame = crate::queue::presented();
    if CHANGED.load(Relaxed) {
        tracing::info!(frame, "{SWITCH}: the changed program {PROGRAM:016x} is dispatched, tiles are left out zone by zone");
    } else {
        tracing::warn!(frame, "{SWITCH}: the title's own program {PROGRAM:016x} is dispatched, the switch does NOTHING in this run");
    }
}

#[cfg(test)]
mod tests;
