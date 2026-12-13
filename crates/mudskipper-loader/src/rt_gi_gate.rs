//! The title's own gate of one ray-traced light pass (`MUD_RT_GI_GATE`, off
//! without it; the decompile plan's R1.1 / chapter 7 P3, 2026-12-11).
//!
//! What the title does (the title's executable 1.0.2.1, image offsets; read
//! from the executable's code, 2026-12-11):
//!
//! - `globalIlluminationQuality` picks one of four 256-byte presets at
//!   +0x6b4d760 (getter +0x5451e10, live level +0x6b4def4 clamped 0..3).
//!   Bytes +0xbf, +0xc0 and +0xc1 of a preset are a mask of the views (the
//!   view index at TLS +0x9a0): +0xbf view 0, +0xc0 view 1, +0xc1 view 2.
//!   The presets hold 0/0/0 (level 0), 1/1/0 (levels 1 to 3).
//! - Only two functions read the mask, both in the reflections' system
//!   (`sr_tracing` and `sr_denoising`, whose master enable is the byte
//!   +0x876e10c): +0x3598fe0, which records one `sr_tracing` pass (its
//!   program from `sr_tracing`'s first technique, five resources bound:
//!   +0x876e370, +0x876e3a0, +0x876e2d0, +0x876e480, +0x876e468), and
//!   +0xa52d90, the five barriers before it on the same resources. Both
//!   test the same gates (+0x876e10c == 1, +0x876e1c0 & 1, the tunables
//!   +0xab4a5e8 <= 0 and +0xab4a470 > 0) and then the view's bit. Clearing
//!   the bit means that pass and its barriers are not recorded in that
//!   view; every other pass of the chain is (their own gates are the
//!   master byte and the view index alone).
//! - Bytes +0xbc..+0xbe are not gates: +0x358df90 and +0x3594a70 pack them
//!   into bits 0..2 of a word of the passes' constants. They are left as
//!   they are.
//!
//! What it does not do, and why (the plan's hope was "no screen probes,
//! irradiance gather or primary gather"): the screen probes and the
//! irradiance cache are other systems (`indirect_diffuse_lighting`, enable
//! +0x876a0d8; `indirect_light_probes`) the mask does not reach. Their
//! enables, and the reflections' master byte +0x876e10c, turn whole
//! systems off: then the getters of their results (+0x50cde10 for the
//! reflections' system, +0x55beea0 and kin for the diffuse light) hand the
//! lighting the title's 1x1 black default (`[+0xa958670] + 0x28`), so the
//! light the stand-in (`mudskipper_gpu::ambient`) writes into the screen
//! probes' resolve output would never be read, and the reflections would
//! go too. So only the mask is patched.
//!
//! `MUD_RT_GI_GATE`:
//! - unset, `0` or `off`: nothing changed;
//! - `1`, `on` or `all`: the bit of every view cleared in all four presets;
//! - `views:<list>` (digits 0 to 2 parted by commas, spaces or `+`): those
//!   views' bits alone, so each can be tested on its own.
//!
//! The patch: the presets' seven bytes +0xbc..+0xc2 of each level are
//! compared with the build's (and the getter's code and both readers' code
//! with theirs) before anything is written; another build of the title is
//! left alone and said so. The table is data the title never writes, so
//! the change holds for the run at every level the settings pick.

use crate::frame_rate::Patched;
use crate::resolution::Site;

/// The four presets and their size.
pub const TABLE: usize = 0x6b4_d760;
pub const PRESET: usize = 0x100;
pub const LEVELS: usize = 4;
/// The live level the getter is handed.
pub const LEVEL: usize = 0x6b4_def4;
/// The first byte compared in each preset (the constants' feature bytes),
/// then the view mask at [`MASK`].
pub const FEATURES: usize = 0xbc;
pub const MASK: usize = 0xbf;
/// The number of views the mask has.
pub const VIEWS: u8 = 3;

/// Bytes +0xbc..+0xc2 of each level, as the build has them.
pub static EXPECTED: [[u8; 7]; LEVELS] =
    [[0, 0, 0, 0, 0, 0, 0], [1, 1, 1, 1, 1, 0, 0], [1, 1, 1, 1, 1, 0, 1], [1, 1, 1, 1, 1, 0, 1]];

/// `gi_preset_get`: `cmp ecx, 3 ; mov eax, 3 ; cmovl eax, ecx ; mov ecx, eax
/// ; sar ecx, 1fh ; andn ecx, ecx, eax ; lea rax, [+0x6b4d760]`.
pub const GETTER: Site = Site {
    at: 0x545_1e10,
    what: "the GI preset getter",
    bytes: &[
        0x83, 0xf9, 0x03, 0xb8, 0x03, 0x00, 0x00, 0x00, 0x0f, 0x4c, 0xc1, 0x89, 0xc1, 0xc1, 0xf9, 0x1f, 0xc4, 0xe2, 0x70, 0xf2,
        0xc8, 0x48, 0x8d, 0x05, 0x34, 0xb9, 0x6f, 0x01,
    ],
};

/// The pass's gate in +0x3598fe0: `mov ecx, [level] ; call getter ;
/// vmovss xmm0, [+0xab4a5e8] ; vxorps ; vucomiss ; ja out ; movzx ecx,
/// [rax+0c0h] ; movzx edx, [rax+0bfh] ; movzx eax, [rax+0c1h]`.
pub const PASS_GATE: Site = Site {
    at: 0x359_9017,
    what: "the pass's view gate",
    bytes: &[
        0x8b, 0x0d, 0xd7, 0x4e, 0x5b, 0x03, 0xe8, 0xee, 0x8d, 0xeb, 0x01, 0xc5, 0xfa, 0x10, 0x05, 0xbe, 0x15, 0x5b, 0x07, 0xc5,
        0xf0, 0x57, 0xc9, 0xc5, 0xf8, 0x2e, 0xc1, 0x0f, 0x87, 0x95, 0x03, 0x00, 0x00, 0x0f, 0xb6, 0x88, 0xc0, 0x00, 0x00, 0x00,
        0x0f, 0xb6, 0x90, 0xbf, 0x00, 0x00, 0x00, 0x0f, 0xb6, 0x80, 0xc1, 0x00, 0x00, 0x00,
    ],
};

/// The same gate in +0xa52d90, the pass's barriers.
pub const BARRIER_GATE: Site = Site {
    at: 0xa5_2dbf,
    what: "the barriers' view gate",
    bytes: &[
        0x8b, 0x0d, 0x2f, 0xb1, 0x0f, 0x06, 0xe8, 0x46, 0xf0, 0x9f, 0x04, 0xc5, 0xfa, 0x10, 0x05, 0x16, 0x78, 0x0f, 0x0a, 0xc5,
        0xf0, 0x57, 0xc9, 0xc5, 0xf8, 0x2e, 0xc1, 0x0f, 0x87, 0x17, 0x02, 0x00, 0x00, 0x0f, 0xb6, 0x88, 0xc0, 0x00, 0x00, 0x00,
        0x0f, 0xb6, 0x90, 0xbf, 0x00, 0x00, 0x00, 0x0f, 0xb6, 0x80, 0xc1, 0x00, 0x00, 0x00,
    ],
};

/// The views `spec` asks to gate, as a mask (bit `v`: view `v`): `None`
/// for off, `Err` for a malformed one.
pub fn parse(spec: &str) -> Result<Option<u8>, String> {
    let spec = spec.trim();
    match spec.to_ascii_lowercase().as_str() {
        "" | "0" | "off" => return Ok(None),
        "1" | "on" | "all" => return Ok(Some((1 << VIEWS) - 1)),
        _ => {}
    }
    let Some(list) = spec.get(..6).filter(|p| p.eq_ignore_ascii_case("views:")).map(|_| &spec[6..]) else {
        return Err("expected 0, 1 or views:<list of 0, 1, 2>".into());
    };
    let mut mask = 0u8;
    for word in list.split([',', ' ', '+', ';']).map(str::trim).filter(|w| !w.is_empty()) {
        match word.parse::<u8>() {
            Ok(v) if v < VIEWS => mask |= 1 << v,
            _ => return Err(format!("{word}: not a view (0, 1 or 2)")),
        }
    }
    if mask == 0 {
        return Err("no view named".into());
    }
    Ok(Some(mask))
}

/// `MUD_RT_GI_GATE`: the views asked, `None` if unset, off or malformed
/// (said why).
pub fn asked() -> Option<u8> {
    let spec = std::env::var("MUD_RT_GI_GATE").ok()?;
    match parse(&spec) {
        Ok(mask) => mask,
        Err(why) => {
            eprintln!("Mudskipper: MUD_RT_GI_GATE={spec}: {why}");
            tracing::warn!(spec, why, "RT GI gate: not understood, nothing changed (MUD_RT_GI_GATE)");
            None
        }
    }
}

/// The views of `mask`, as words for the log.
pub fn views_text(mask: u8) -> String {
    (0..VIEWS).filter(|v| mask & (1 << v) != 0).map(|v| v.to_string()).collect::<Vec<_>>().join(",")
}

/// Level `level`'s bytes +0xbc..+0xc2 as the build has them, compared
/// before writing.
pub fn site(level: usize) -> Site {
    Site { at: TABLE + level * PRESET + FEATURES, what: "a GI preset's feature and view bytes", bytes: &EXPECTED[level] }
}

/// What goes at [`site`]`(level)` for `mask`: the same bytes, the views'
/// bits of the mask cleared.
pub fn bytes(level: usize, mask: u8) -> [u8; 7] {
    let mut b = EXPECTED[level];
    for v in 0..VIEWS {
        if mask & (1 << v) != 0 {
            b[MASK - FEATURES + usize::from(v)] = 0;
        }
    }
    b
}

/// Applies the gate for `mask` to the image of `size` bytes at `base`:
/// every site compared first, then the four levels written.
///
/// # Safety
/// The image of `size` bytes at `base` stays mapped and no thread runs its
/// code yet.
#[cfg(windows)]
pub unsafe fn apply(base: usize, size: usize, mask: u8) -> Patched {
    let code = [&GETTER, &PASS_GATE, &BARRIER_GATE];
    let data: Vec<Site> = (0..LEVELS).map(site).collect();
    for s in code.into_iter().chain(&data) {
        // SAFETY: the caller's promise.
        match unsafe { crate::resolution::matches(base, size, s) } {
            Patched::Done => {}
            other => return other,
        }
    }
    for (level, s) in data.iter().enumerate() {
        // SAFETY: the caller's promise; the bytes were compared above.
        match unsafe { crate::resolution::write(base, size, s, &bytes(level, mask)) } {
            Patched::Done => {}
            // A level written and a later one not would leave the gate
            // half done; the comparisons above make this not happen.
            other => return other,
        }
    }
    Patched::Done
}

/// Reads the switch and applies the gate if asked; a line in the log and on
/// standard output.
///
/// # Safety
/// The image of `size` bytes at `base` stays mapped and no thread runs its
/// code yet.
#[cfg(windows)]
pub unsafe fn apply_asked(base: usize, size: usize) {
    let Some(mask) = asked() else { return };
    let views = views_text(mask);
    // SAFETY: the caller's promise.
    let done = unsafe { apply(base, size, mask) };
    let at = format!("{TABLE:#x}");
    match done {
        Patched::Done => tracing::warn!(
            table = %at,
            views = %views,
            "RT GI gate (MUD_RT_GI_GATE): the GI presets' view bits cleared at all four levels for these views; the title records \
             neither its gated sr_tracing pass (title+0x3598fe0) nor its barriers (title+0xa52d90) in them. The screen probes, the \
             irradiance cache and the rest of the chain still run (their gates are not these bits)"
        ),
        Patched::Differs => {
            tracing::warn!(table = %at, "RT GI gate: not patched, the title's bytes are not the ones expected (another build?)")
        }
        Patched::Failed(why) => tracing::warn!(table = %at, why, "RT GI gate: not patched"),
    }
    println!("RT GI gate: views {views} at title+{at}: {done:?}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_is_read() {
        for off in ["", " ", "0", "off", "OFF"] {
            assert_eq!(parse(off), Ok(None), "{off}");
        }
        for all in ["1", "on", "All"] {
            assert_eq!(parse(all), Ok(Some(0b111)), "{all}");
        }
        assert_eq!(parse("views:0"), Ok(Some(0b001)));
        assert_eq!(parse("views:1"), Ok(Some(0b010)));
        assert_eq!(parse("Views: 0, 2"), Ok(Some(0b101)));
        assert_eq!(parse("views:0+1"), Ok(Some(0b011)));
        for bad in ["views:", "views:3", "views:x", "2", "view0", "yes"] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        assert_eq!(views_text(0b101), "0,2");
    }

    #[test]
    fn only_the_mask_bytes_change() {
        assert_eq!(bytes(1, 0b111), [1, 1, 1, 0, 0, 0, 0]);
        assert_eq!(bytes(2, 0b001), [1, 1, 1, 0, 1, 0, 1]);
        assert_eq!(bytes(3, 0b010), [1, 1, 1, 1, 0, 0, 1]);
        // Level 0 has no view on; the vehicles' byte +0xc2 is never touched.
        assert_eq!(bytes(0, 0b111), EXPECTED[0]);
        for level in 0..LEVELS {
            assert_eq!(bytes(level, 0b111)[..3], EXPECTED[level][..3]);
            assert_eq!(bytes(level, 0b111)[6], EXPECTED[level][6]);
            assert_eq!(site(level).at, 0x6b4_d760 + level * 0x100 + 0xbc);
        }
    }

    /// The rel32 target of the instruction whose displacement is at `disp`
    /// of `site`'s bytes and which ends at `end` of them.
    fn target(site: &Site, disp: usize, end: usize) -> i64 {
        (site.at + end) as i64 + i64::from(i32::from_le_bytes(site.bytes[disp..disp + 4].try_into().unwrap()))
    }

    #[test]
    fn the_code_names_the_table_and_the_level() {
        assert_eq!(target(&GETTER, 24, 28), TABLE as i64, "lea rax, [table]");
        for gate in [&PASS_GATE, &BARRIER_GATE] {
            assert_eq!(target(gate, 2, 6), LEVEL as i64, "{}: mov ecx, [level]", gate.what);
            assert_eq!(target(gate, 7, 11), GETTER.at as i64, "{}: call getter", gate.what);
            assert_eq!(target(gate, 15, 19), 0xab4_a5e8, "{}: the tunable", gate.what);
            // movzx ecx, [rax+0c0h] ; movzx edx, [rax+0bfh] ; movzx eax, [rax+0c1h]
            assert_eq!([gate.bytes[36], gate.bytes[43], gate.bytes[50]], [0xc0, 0xbf, 0xc1], "{}", gate.what);
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_fake_image_is_gated_and_another_build_left_alone() {
        // Zeros up to the table (pages the allocator hands out untouched),
        // the sites' bytes in place.
        let size = TABLE + LEVELS * PRESET;
        let mut image = vec![0u8; size];
        let put = |image: &mut Vec<u8>, s: &Site| image[s.at..s.at + s.bytes.len()].copy_from_slice(s.bytes);
        put(&mut image, &GETTER);
        put(&mut image, &PASS_GATE);
        put(&mut image, &BARRIER_GATE);
        for level in 0..LEVELS {
            put(&mut image, &site(level));
        }
        let levels = |image: &Vec<u8>| -> Vec<[u8; 7]> {
            (0..LEVELS).map(|l| image[TABLE + l * PRESET + FEATURES..][..7].try_into().unwrap()).collect()
        };
        // A level's bytes not the build's (level 2's +0xc2, 1 in the
        // build, made 0): nothing written at all.
        let odd = TABLE + 2 * PRESET + 0xc2;
        assert_eq!(image[odd], 1);
        image[odd] = 0;
        let before = levels(&image);
        // SAFETY: our own buffer of `size` bytes; nothing runs it.
        assert_eq!(unsafe { apply(image.as_mut_ptr() as usize, size, 0b111) }, Patched::Differs);
        assert_eq!(levels(&image), before);
        // The build's bytes: every level gated for view 0 alone.
        image[odd] = 1;
        // SAFETY: as above.
        assert_eq!(unsafe { apply(image.as_mut_ptr() as usize, size, 0b001) }, Patched::Done);
        assert_eq!(levels(&image), (0..LEVELS).map(|l| bytes(l, 0b001)).collect::<Vec<_>>());
    }
}
