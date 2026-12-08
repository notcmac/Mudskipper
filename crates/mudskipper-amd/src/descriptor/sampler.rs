//! Samplers: the host's description of a PC or console sampler (spec:
//! `spec-descriptors.md` 3.6), interned (the title has a few hundred).
//!
//! `MUD_ANISO` (default 16; `0`/`off` the title's own) raises the
//! anisotropy of samplers that already filter anisotropically and nothing
//! else: bilinear and trilinear samplers also read data at a named level
//! (a depth pyramid's), and sharpening them left things unseen or seen
//! through.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock, PoisonError};

/// `D3D12_SAMPLER_DESC`, plain (bits of its floats kept, so it hashes).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Host {
    pub(crate) filter: u32,
    pub(crate) address: [u32; 3],
    pub(crate) bias: u32,
    pub(crate) anisotropy: u32,
    pub(crate) compare: u32,
    pub(crate) border: [u32; 4],
    pub(crate) min_lod: u32,
    pub(crate) max_lod: u32,
}

const BIAS_MIN: f32 = -16.0;
const BIAS_MAX: f32 = 15.99;
const ANISOTROPIC: u32 = 0x40;

fn finite_lod(value: f32, fallback: f32) -> f32 {
    if value.is_nan() { fallback } else { value.clamp(-f32::MAX, f32::MAX) }
}

fn address_mode(mode: u32) -> u32 {
    match mode {
        1..=5 => mode,
        // Mirror once with a border or half border.
        7 | 8 => 5,
        // Half border and anything unknown: clamp.
        _ => 3,
    }
}

/// The anisotropy `MUD_ANISO` asks for (0: the title's).
fn aniso_asked(value: Option<&str>) -> u32 {
    match value.map(str::trim) {
        Some("0" | "off") => 0,
        v => v.and_then(|v| v.parse::<u32>().ok()).filter(|n| (2..=16).contains(n)).unwrap_or(16),
    }
}

fn aniso() -> u32 {
    static ASKED: OnceLock<u32> = OnceLock::new();
    *ASKED.get_or_init(|| aniso_asked(std::env::var("MUD_ANISO").ok().as_deref()))
}

/// Raises the anisotropy of an anisotropic sampler without reduction.
fn sharpened(mut host: Host, asked: u32) -> Host {
    if host.filter >> 7 & 3 == 0 && host.filter & ANISOTROPIC != 0 && asked >= 2 {
        host.anisotropy = host.anisotropy.max(asked).min(16);
    }
    host
}

/// The anisotropy a sampler of `filter` gets for its own `anisotropy`
/// (`MUD_ANISO`; the same rule for static samplers).
pub(crate) fn anisotropy_for(filter: u32, anisotropy: u32) -> u32 {
    let host = Host { filter, address: [0; 3], bias: 0, anisotropy, compare: 0, border: [0; 4], min_lod: 0, max_lod: 0 };
    sharpened(host, aniso()).anisotropy
}

/// A PC sampler description's 13 words.
pub(crate) fn pc(words: &[u32; 13]) -> Host {
    sharpened(
        Host {
            filter: words[0],
            address: [words[1], words[2], words[3]],
            bias: words[4],
            anisotropy: words[5],
            compare: words[6],
            border: [words[7], words[8], words[9], words[10]],
            min_lod: words[11],
            max_lod: words[12],
        },
        aniso(),
    )
}

/// The console's 27 words: w1 mag, w2 min (0 point, 1 bilinear, 2 aniso
/// point, 3 aniso bilinear), w3 mip (0 none, 1 point, 2 linear), w5 mode
/// (0 plain, 1 min, 2 max), w6-8 address, w9-11 min/max LOD and bias, w13
/// anisotropy, w16 comparison, w17-20 border.
pub(crate) fn console(words: &[u32; 27]) -> Host {
    console_with(words, aniso())
}

fn console_with(words: &[u32; 27], asked: u32) -> Host {
    let f = |i: usize| f32::from_bits(words[i]);
    let (mag, min, mip, mode, compare) = (words[1], words[2], words[3], words[5], words[16]);
    let linear = |f: u32| u32::from(f == 1 || f == 3);
    let anisotropic = mag >= 2 || min >= 2;
    let compares = (2..=7).contains(&compare);
    let reduction = match mode {
        1 => 2,
        2 => 3,
        _ => u32::from(compares),
    };
    let filter = if anisotropic { 0x55 } else { linear(min) << 4 | linear(mag) << 2 | u32::from(mip == 2) };
    let min_lod = finite_lod(f(9), 0.0);
    // Without a mip filter the console clamps sampling to the min LOD.
    let max_lod = if mip == 0 { min_lod } else { finite_lod(f(10), min_lod).max(min_lod) };
    let bias = if f(11).is_nan() { 0.0 } else { f(11).clamp(BIAS_MIN, BIAS_MAX) };
    sharpened(
        Host {
            filter: reduction << 7 | filter,
            address: [address_mode(words[6]), address_mode(words[7]), address_mode(words[8])],
            bias: bias.to_bits(),
            anisotropy: if anisotropic { words[13].clamp(1, 16) } else { 1 },
            compare: if reduction == 1 { compare } else { 1 },
            border: [words[17], words[18], words[19], words[20]],
            min_lod: min_lod.to_bits(),
            max_lod: max_lod.to_bits(),
        },
        asked,
    )
}

static SAMPLERS: Mutex<Option<(Vec<Host>, HashMap<Host, u32>)>> = Mutex::new(None);

pub(crate) fn intern(host: Host) -> u32 {
    let mut guard = SAMPLERS.lock().unwrap_or_else(PoisonError::into_inner);
    let (list, by) = guard.get_or_insert_with(Default::default);
    *by.entry(host).or_insert_with(|| {
        list.push(host);
        (list.len() - 1) as u32
    })
}

pub(crate) fn get(id: u32) -> Option<Host> {
    let guard = SAMPLERS.lock().unwrap_or_else(PoisonError::into_inner);
    guard.as_ref()?.0.get(id as usize).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(set: &[(usize, u32)]) -> [u32; 27] {
        let mut w = [0u32; 27];
        for &(i, v) in set {
            w[i] = v;
        }
        w
    }

    #[test]
    fn aniso_is_raised_only_on_anisotropic_samplers() {
        let aniso = console_with(&words(&[(1, 3), (2, 3), (3, 2), (13, 4), (10, 13.0f32.to_bits())]), 16);
        assert_eq!((aniso.filter, aniso.anisotropy), (0x55, 16));
        let trilinear = console_with(&words(&[(1, 1), (2, 1), (3, 2), (10, 13.0f32.to_bits())]), 16);
        assert_eq!((trilinear.filter, trilinear.anisotropy), (0x15, 1));
        let off = console_with(&words(&[(1, 3), (2, 3), (3, 2), (13, 4)]), 0);
        assert_eq!(off.anisotropy, 4);
        assert_eq!([aniso_asked(None), aniso_asked(Some("off")), aniso_asked(Some("8"))], [16, 0, 8]);
    }

    #[test]
    fn comparison_and_lod_rules() {
        // A shadow sampler: comparison LESS, no mip filter.
        let s = console_with(&words(&[(1, 1), (2, 1), (16, 2), (9, 2.0f32.to_bits()), (10, 9.0f32.to_bits())]), 16);
        assert_eq!(s.filter, 0x80 | 0x14);
        assert_eq!(s.compare, 2);
        assert_eq!(s.max_lod, 2.0f32.to_bits());
        // Half border clamps; mirror-once-border mirrors once.
        let a = console_with(&words(&[(6, 6), (7, 7), (8, 1)]), 16);
        assert_eq!(a.address, [3, 5, 1]);
    }

    #[test]
    fn samplers_are_interned() {
        let a = pc(&[0x15, 1, 1, 1, 0, 1, 1, 0, 0, 0, 0, 0, 0x7f7f_ffff]);
        assert_eq!(intern(a), intern(a));
        assert_eq!(get(intern(a)), Some(a));
    }
}
