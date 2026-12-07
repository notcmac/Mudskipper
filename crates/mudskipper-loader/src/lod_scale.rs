//! The title's level-of-detail distance (`MUD_LOD_SCALE`, off without it):
//! how far from the camera it keeps its detailed models and their textures
//! before it swaps to the plainer ones.
//!
//! What the title does (the title's executable 1.0.2.1, image offsets):
//!
//! - Its settings hold `lodScale`, a float at +0xd4 of the settings object
//!   (`title_quality` has the object). Its defaults (+0x5b37921) set 0.75
//!   (`mov dword [rsi+0xd4], 0x3f400000`); the settings file can hold another.
//! - The settings apply, +0x22434a0, loads it at +0x224360a, stores it to the
//!   global +0xa15e200 and hands it in `xmm0` to +0x5edebc0, which keeps
//!   `min(lodScale, 1.0) * 950 + 50` at +0x6b520b0 (762.5 at 0.75, 1000 at
//!   1.0). The global is read through +0x45f460 (with a floor of 1.0 in one
//!   mode) and divided by at +0x3e579ed.
//!
//! The patch: those two instructions (the load from the settings and the
//! store to the global) become `mov eax, <scale> ; vmovd xmm0, eax ; mov
//! [+0xa15e200], eax ; nop`, the same length. The global and the call after
//! see the scale asked for; the settings object keeps its own value, so
//! nothing of this is written back to the settings file. Every apply (at load,
//! and after the overlay's menu changes a setting) runs the same code.
//!
//! The bytes are compared before anything is written; another build of the
//! title is left alone and said so.

use crate::frame_rate::Patched;
use crate::resolution::Site;

/// The global the title keeps its LOD scale in.
pub const GLOBAL: usize = 0xa15e200;

/// +0x22434a0 at +0x224360a: `vmovss xmm0, [rsi+0d4h] ; vmovss
/// [+0xa15e200], xmm0`.
pub const SITE: Site = Site {
    at: 0x224360a,
    what: "settings' LOD scale applied",
    bytes: &[
        0xc5, 0xfa, 0x10, 0x86, 0xd4, 0x00, 0x00, 0x00, // vmovss xmm0, [rsi+0d4h]
        0xc5, 0xfa, 0x11, 0x05, 0xe6, 0xab, 0xf1, 0x07, // vmovss [+0xa15e200], xmm0
    ],
};

/// The scales taken: below 0.5 detail goes before it does on a console;
/// above 2.0 the title streams far more than it was made to.
pub const RANGE: std::ops::RangeInclusive<f32> = 0.5..=2.0;

/// `MUD_LOD_SCALE=<s>`, 0.5 to 2.0 (the console's 0.75; 1.0 and up push
/// detail farther out). `None` if unset or out of range (said why).
pub fn asked() -> Option<f32> {
    let spec = std::env::var("MUD_LOD_SCALE").ok()?;
    let scale = parse(&spec);
    if scale.is_none() {
        eprintln!("Mudskipper: MUD_LOD_SCALE={spec}: expected 0.5 to 2.0");
    }
    scale
}

pub fn parse(spec: &str) -> Option<f32> {
    spec.trim().parse::<f32>().ok().filter(|s| RANGE.contains(s))
}

/// What goes at [`SITE`] for `scale` (the same length).
pub fn code(scale: f32) -> Vec<u8> {
    let mut c = vec![0xb8]; // mov eax, scale
    c.extend(scale.to_bits().to_le_bytes());
    c.extend([0xc5, 0xf9, 0x6e, 0xc0]); // vmovd xmm0, eax
    c.extend([0x89, 0x05]); // mov [global], eax
    let next = SITE.at + c.len() + 4;
    c.extend(((GLOBAL as i64 - next as i64) as i32).to_le_bytes());
    c.resize(SITE.bytes.len(), 0x90);
    c
}

/// Applies what `MUD_LOD_SCALE` asks for; a line in the log and on standard
/// output.
///
/// # Safety
/// The image of `size` bytes at `base` stays mapped and no thread runs its
/// code yet.
#[cfg(windows)]
pub unsafe fn apply_asked(base: usize, size: usize) {
    let Some(scale) = asked() else { return };
    // SAFETY: the caller's promise.
    let done = unsafe { crate::resolution::write(base, size, &SITE, &code(scale)) };
    let offset = format!("{:#x}", SITE.at);
    match done {
        Patched::Done => tracing::info!(site = %offset, what = SITE.what, scale, "LOD scale: patched"),
        Patched::Differs => tracing::warn!(site = %offset, what = SITE.what, "LOD scale: not patched, the title's bytes there are not the ones expected (another build?)"),
        Patched::Failed(why) => tracing::warn!(site = %offset, what = SITE.what, why, "LOD scale: not patched"),
    }
    println!("LOD scale: {} ({scale}) at title+{offset}: {done:?}", SITE.what);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scales_are_parsed() {
        assert_eq!(parse("1"), Some(1.0));
        assert_eq!(parse(" 1.5 "), Some(1.5));
        assert_eq!(parse("0.5"), Some(0.5));
        assert_eq!(parse("2.0"), Some(2.0));
        for bad in ["", "0", "0.4", "2.01", "-1", "nan", "inf", "far"] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_site_stores_to_the_global() {
        let disp = i32::from_le_bytes(SITE.bytes[12..16].try_into().unwrap());
        assert_eq!((SITE.at + 16) as i64 + i64::from(disp), GLOBAL as i64);
    }

    #[test]
    fn the_code_loads_the_scale_and_stores_it_to_the_same_global() {
        let c = code(1.25);
        assert_eq!(c.len(), SITE.bytes.len());
        assert_eq!(c[0], 0xb8);
        assert_eq!(f32::from_bits(u32::from_le_bytes(c[1..5].try_into().unwrap())), 1.25);
        assert_eq!(&c[5..9], &[0xc5, 0xf9, 0x6e, 0xc0]);
        assert_eq!(&c[9..11], &[0x89, 0x05]);
        let disp = i32::from_le_bytes(c[11..15].try_into().unwrap());
        assert_eq!((SITE.at + 15) as i64 + i64::from(disp), GLOBAL as i64);
        assert_eq!(c[15], 0x90);
    }
}
