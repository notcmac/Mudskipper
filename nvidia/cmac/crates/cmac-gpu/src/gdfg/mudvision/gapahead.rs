//! GDFG's classed, reactive and thin rules for the slides along N's own motion (`CMAC_AMD_MUDVISION_GAPAHEAD`, AMD
//! only, under the master, and only with an edge part on: slides 0-1 go through `gapframe::record_edges`). GDFG's
//! own passes (`gdfg.hlsl`, `gapframe.rs`'s `SOURCE`) are untouched: these are Mud-Vision's copies, ext.w bits of the
//! edge passes' ahead pass (`gapframe.rs` `EDGE_EDITS`; the CPU twin is `edges::twin`).
//!
//! What GDFG does (gdfg.hlsl) and what the gap slides take of it:
//! - **class** (bit 16; gdfg.hlsl:448-450, 508-514: a classed surface keeps its own motion, never another that
//!   agrees on the road beside it): x whose N surface is of a stencil class (people, hair, vehicles, movers,
//!   foliage: the stash's fourth channel) and is still there along its own motion (x - s v(x) the same surface by
//!   12 % and of the same class) keeps that point, never a farther surface found by another start, by the
//!   background's motion, by the reveal's pick or by CHASE's walk. Hair moves with motion that differs texel to
//!   texel: no start lands, and a start of the background's motion lands on the far side of the hair's edge (the
//!   hair specks of slides 0-1). Where x's own motion steps off its surface (a mover's trailing band, what it
//!   reveals) nothing changes.
//! - **react** (bit 32; gdfg.hlsl:222-226 `pulled`, 509-510): a reactive point (the game's masks: level 2 to 7 of
//!   7) is pulled toward N's own point by its level, as mode 0 pulls (slide.hlsl), and one at half or more keeps
//!   its own motion as a classed one does. Sent only while mode 0 pulls too (STEADY's REACT off): the slides agree
//!   either way. With no masks in the stash (the default) every level is 0 or 1 and nothing changes.
//! - **thin** (bit 64; gdfg.hlsl:517-535: a thin thing, the depth stepping within a render pixel): x's N texel in a
//!   run of one surface at most 1 + 2 rims long along its row or column (a render texel wide before the stash grew
//!   it: 3 texels after the stash pass's 3 x 3 dilation, 5 after the mending pass's as well; a wire, a strand, a
//!   leaf) keeps its own motion as a classed one does: no far search over the edge.
//! - Every hold asks x's own texel to be no rim the stash grew a thing by (all texels within a rim of it of its
//!   surface): there the picture is what lies beside the thing, and holding it drew a halo (the twin's hair).
//! - **point** (bit 128, asked for by name only): a thin source is read as one point of the picture, no Catmull-Rom
//!   over its edge. GDFG's reason (two half-bright copies of two frames shown as one sharp one) has no match in a
//!   slide made of one frame, and the twin finds it mixed: it cuts the held wire of
//!   `edges::tests::a_thin_wire_whose_motion_differs_texel_to_texel_is_not_cut` again (its held point lies half a pixel
//!   off the wire, and the nearest pixel is the background). So it is not in `all`.
//!
//! Values: `all` (the default under the master: class, react, thin), `off` (the edge passes as before, byte for
//! byte), one part alone (`class`, `react`, `thin`, `point`), or `all+point`. The off words are the sibling
//! switches' (`0`, `off`, `false`, `no`). Any other card, or the master off: off.

use std::sync::OnceLock;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering::Relaxed;

pub(crate) const GAPAHEAD: &str = "CMAC_AMD_MUDVISION_GAPAHEAD";

/// The ahead pass's ext.w bits (`EDGE_EDITS`' `mv_bits`; 1 to 8 are the edge parts' and STEADY's).
pub(crate) mod bit {
    pub const CLASS: u32 = 16;
    pub const REACT: u32 = 32;
    pub const THIN: u32 = 64;
    pub const POINT: u32 = 128;
    /// Unset, empty, `all`, `on`: these.
    pub const ALL: u32 = CLASS | REACT | THIN;
    /// Every bit of this switch's (what the ahead pass may be sent of it).
    pub const EVERY: u32 = CLASS | REACT | THIN | POINT;
    /// No part: sent beside them when the mending pass dilates the stash once more (`Edges::dilate`), so the thin
    /// run and the rim the stash grew things by are 2 texels a side, not 1.
    pub const DILATED: u32 = 256;
}

/// The value's parts as bits (pure): unset or empty `all`; an unknown word warns (through the shared
/// `cmac_core::switch::word_in`) and keeps `all`. `master`: Mud-Vision asked for on an AMD card; without it none.
pub(crate) fn parse(raw: Option<&str>, master: bool) -> u32 {
    if !master {
        return 0;
    }
    const WORDS: [&str; 14] = ["all", "on", "1", "true", "yes", "off", "0", "false", "no", "class", "react", "thin", "point", "all+point"];
    const BITS: [u32; 14] = [bit::ALL, bit::ALL, bit::ALL, bit::ALL, bit::ALL, 0, 0, 0, 0, bit::CLASS, bit::REACT, bit::THIN, bit::POINT, bit::EVERY];
    let raw = raw.map(|r| {
        let t = r.trim();
        t.strip_prefix('"').and_then(|t| t.strip_suffix('"')).unwrap_or(t).trim()
    });
    match cmac_core::switch::word_in(GAPAHEAD, raw.map(std::ffi::OsStr::new), &WORDS) {
        Some(w) => WORDS.iter().position(|x| *x == w).map_or(bit::ALL, |i| BITS[i]),
        None => bit::ALL,
    }
}

/// The bits the ahead pass is sent (pure): `parts` ([`flags`]) without REACT while mode 0 does not pull (`steady`,
/// STEADY's flags: its REACT part on), so slides 0-1 and slide 2 treat reactive points alike.
pub(crate) fn ahead_bits(parts: u32, steady: u32) -> u32 {
    if steady & super::steady::flag::REACT != 0 { parts & !bit::REACT } else { parts }
}

/// Gap slides recorded by the edge passes since the start: [with any rule sent, with REACT's pull, with POINT's
/// read] (1012 aux [`super::present`]'s gap-ahead line).
static SLIDES: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// One gap slide recorded by `gapframe::record_edges` with `rules` (the [`ahead_bits`] it was given; only
/// [`bit::EVERY`] is sent). Nothing counted with none.
pub(crate) fn count_slide(rules: u32) {
    let rules = rules & bit::EVERY;
    if rules == 0 {
        return;
    }
    SLIDES[0].fetch_add(1, Relaxed);
    if rules & bit::REACT != 0 {
        SLIDES[1].fetch_add(1, Relaxed);
    }
    if rules & bit::POINT != 0 {
        SLIDES[2].fetch_add(1, Relaxed);
    }
}

/// [`SLIDES`] since the start: [with any rule, with the reactive pull, with the point read].
pub(crate) fn counts() -> [u64; 3] {
    std::array::from_fn(|i| SLIDES[i].load(Relaxed))
}

static FLAGS: OnceLock<u32> = OnceLock::new();

/// The parts on for this run (read once; said once in the log and the black box when the switch is set). None
/// without an edge part on: `EDGES=off` is the plain gap frame.
pub(crate) fn flags() -> u32 {
    *FLAGS.get_or_init(|| {
        let cfg = super::switches::config();
        let raw = std::env::var(GAPAHEAD).ok();
        let bits = if cfg.edges.any() { parse(raw.as_deref(), cfg.master) } else { 0 };
        if let Some(raw) = &raw {
            let amd = crate::amd_speed::amd();
            tracing::info!(amd, bits, value = %raw, "{GAPAHEAD}: Mud-Vision's switch (AMD cards only)");
            crate::blackbox::note_speed_switch(GAPAHEAD, amd && bits != 0);
        }
        bits
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_by_default_under_the_master_and_none_without_it() {
        assert_eq!(parse(None, true), bit::ALL);
        assert_eq!(parse(Some(""), true), bit::ALL);
        assert_eq!(parse(Some("all"), true), bit::ALL);
        assert_eq!(parse(Some("typo"), true), bit::ALL, "a typo keeps the default");
        assert_eq!(parse(None, false), 0);
        assert_eq!(parse(Some("all"), false), 0);
        assert_eq!(bit::ALL & bit::POINT, 0, "the point read is asked for by name only");
    }

    #[test]
    fn each_part_alone_and_off() {
        for off in ["off", "0", "false", "no", "OFF"] {
            assert_eq!(parse(Some(off), true), 0, "{off}");
        }
        assert_eq!(parse(Some("class"), true), bit::CLASS);
        assert_eq!(parse(Some("react"), true), bit::REACT);
        assert_eq!(parse(Some("thin"), true), bit::THIN);
        assert_eq!(parse(Some("point"), true), bit::POINT);
        assert_eq!(parse(Some("\"all+point\""), true), bit::EVERY);
    }

    /// The reactive pull goes to the gap slides only while mode 0 pulls too.
    #[test]
    fn react_only_while_mode_0_pulls() {
        use super::super::steady::flag;
        assert_eq!(ahead_bits(bit::ALL, flag::ALL), bit::CLASS | bit::THIN, "STEADY's REACT on (the default): no pull anywhere");
        assert_eq!(ahead_bits(bit::ALL, flag::ALL & !flag::REACT), bit::ALL);
        assert_eq!(ahead_bits(bit::ALL, 0), bit::ALL, "STEADY off: mode 0 pulls, so do the gap slides");
    }

    /// The bits are the ahead pass's (`gapframe.rs`'s `EDGE_EDITS`), above the edge parts' 1 to 8.
    #[test]
    fn the_bits_match_the_shader() {
        let src = include_str!("../gapframe.rs");
        for (b, text) in [(bit::CLASS, "(mv_bits & 16u)"), (bit::REACT, "(mv_bits & 32u)"), (bit::THIN, "(mv_bits & 64u)"), (bit::POINT, "(mv_bits & 128u)")] {
            assert!(src.contains(text), "{text}");
            assert!(b > 8);
        }
        assert!(src.contains("(mv_bits & 112u)"), "the hold's bits: class, react, thin");
        assert!(src.contains("(uint)(ext.w + 0.5) & 256u)") && bit::DILATED == 256, "the rim's bit");
        assert_eq!(bit::CLASS | bit::REACT | bit::THIN, 112);
    }
}
