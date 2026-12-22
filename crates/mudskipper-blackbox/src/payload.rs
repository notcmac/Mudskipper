//! Event payload packing (2026-12-18): the words and codes the GPU crate's
//! event sites put in [`crate::EventRec::p`] and [`crate::EventRec::aux`],
//! and their unpacking for detectors and the report. The layouts are listed
//! in `docs/blackbox.md` ("Event payloads"). Pure.

/// `v` as 16 bits, `0xFFFF` for anything larger (saturating).
pub const fn sat16(v: u64) -> u64 {
    if v > 0xFFFF { 0xFFFF } else { v }
}

/// Four values of 16 bits each (saturating) in one word, `a` lowest.
pub const fn pack_u16x4(a: u64, b: u64, c: u64, d: u64) -> u64 {
    sat16(a) | sat16(b) << 16 | sat16(c) << 32 | sat16(d) << 48
}

/// [`pack_u16x4`]'s four values.
pub const fn unpack_u16x4(w: u64) -> [u64; 4] {
    [w & 0xFFFF, w >> 16 & 0xFFFF, w >> 32 & 0xFFFF, w >> 48]
}

/// "None" in a 16-bit lane (also "this many or more").
pub const NONE16: u64 = 0xFFFF;

/// Two values of 32 bits each (saturating) in one word, `a` low.
pub const fn pack_u32x2(a: u64, b: u64) -> u64 {
    let a = if a > 0xFFFF_FFFF { 0xFFFF_FFFF } else { a };
    let b = if b > 0xFFFF_FFFF { 0xFFFF_FFFF } else { b };
    a | b << 32
}

/// [`pack_u32x2`]'s two values.
pub const fn unpack_u32x2(w: u64) -> [u64; 2] {
    [w & 0xFFFF_FFFF, w >> 32]
}

/// The first 16 hex digits of a key (a pipeline's 32-digit key) as a number;
/// 0 if it is not hex.
pub fn hex_key(key: &str) -> u64 {
    key.get(..16.min(key.len())).and_then(|h| u64::from_str_radix(h, 16).ok()).unwrap_or(0)
}

/// FNV-1a over `parts` (with a 0xFF byte between them): a stable 64-bit hash
/// (the same in every run and build), for log line shapes.
pub fn fnv64(parts: &[&[u8]]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for (i, p) in parts.iter().enumerate() {
        if i > 0 {
            h ^= 0xFF;
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        for &b in *p {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    }
    h
}

/// LateFind / MarkedFind `aux`: the writers of the texture's memory since its
/// upload (bits 0..7: ds, file, guard, copy, back, notice, pager, shader).
pub const WRITER_NAMES: [&str; 8] = ["ds", "file", "guard", "copy", "back", "notice", "pager", "shader"];

/// LateFind `aux`: writer bits, the look that found it, kept past the schedule.
pub const fn late_aux(writers: u8, check: u8, kept: bool) -> u16 {
    writers as u16 | ((check as u16) & 0xF) << 8 | (kept as u16) << 12
}

/// [`late_aux`]'s writer bits, check and kept.
pub const fn unpack_late_aux(aux: u16) -> (u8, u8, bool) {
    (aux as u8, (aux >> 8 & 0xF) as u8, aux >> 12 & 1 != 0)
}

/// LateFind's check: past the schedule (a slot kept looked at again).
pub const CHECK_UNSTEADY: u8 = 0xF;

/// MarkedFind `aux`: writer bits and what made the look (`source + 1`, 0
/// not known).
pub const fn marked_aux(writers: u8, source: u8) -> u16 {
    writers as u16 | ((source as u16) & 0x7F) << 8
}

/// Reupload `aux` bits.
pub mod reupload {
    /// A DirectStorage read into it was on its way at the look.
    pub const DS_AT_FIND: u16 = 1 << 0;
    /// … and at the new upload.
    pub const DS_AT_UPLOAD: u16 = 1 << 1;
    /// The runtime was writing it through its own view at the look.
    pub const COMING_AT_FIND: u16 = 1 << 2;
    /// … and at the new upload.
    pub const COMING_AT_UPLOAD: u16 = 1 << 3;
    /// Its bytes changed between the look and the new upload.
    pub const MOVED: u16 = 1 << 4;
    /// The previous upload's hash is known …
    pub const PREV_KNOWN: u16 = 1 << 5;
    /// … and the new upload's bytes are the same as it.
    pub const SAME_AS_PREV: u16 = 1 << 6;
    /// Bits 8..14: frames between the upload and the look (127 = that or more).
    pub const AFTER_SHIFT: u16 = 8;
}

/// ReuploadSettled `aux` bits.
pub mod settled {
    /// A DirectStorage read into it is on its way now.
    pub const DS_NOW: u16 = 1 << 0;
    /// The runtime is writing it through its own view now.
    pub const COMING_NOW: u16 = 1 << 1;
    /// (Fill-complete release, [`super::stand_in::HELD`]: ended by the cap.)
    pub const CAPPED: u16 = 1 << 2;
}

/// StandInBegin / StandInEnd codes.
pub mod stand_in {
    /// `stand_in`: the gray stand-in texture.
    pub const GRAY: u64 = 1;
    /// `stand_in`: a null view (reads zeros: black, or nothing).
    pub const NULL: u64 = 2;
    /// `stand_in`: the slot held on its last upload while its texture fills
    /// (`MUD_TEX_FILL_COMPLETE`).
    pub const HELD: u64 = 3;
    /// `reason` of GRAY/NULL: `1 + ` the cause (written with a view that
    /// waits, its new view waits for its upload, lists sent before its
    /// texture was made, what it showed went, no room / kept copy changed).
    pub const REASONS: [&str; 5] = ["written", "upload", "lists", "gone", "kept"];
    /// `reason` of HELD: `16 + ` the look path (schedule, news, marks …).
    pub const FILL_BASE: u64 = 16;
    /// StandInBegin `aux` bit: the slot showed a texture until then.
    pub const HAD_TEXTURE: u16 = 1;
    /// StandInBegin `aux` bit (2026-12-18, `crate::slots`): recorded late,
    /// once the stand-in had lasted long; `p1` holds how many µs before
    /// this event it began (not an address).
    pub const LATE: u16 = 2;

    /// `p3` of a StandInBegin: the reason (bits 0..7) and the view's format
    /// and dimension (`fmt_dim` = format | dimension << 16; bits 8..39; 0:
    /// not known), 2026-12-18. Pure.
    pub const fn pack_reason(reason: u64, fmt_dim: u64) -> u64 {
        (reason & 0xFF) | (fmt_dim & 0xFFFF_FFFF) << 8
    }

    /// [`pack_reason`]'s reason, format and dimension.
    pub const fn unpack_reason(p3: u64) -> (u64, u64, u64) {
        (p3 & 0xFF, p3 >> 8 & 0xFFFF, p3 >> 24 & 0xFFFF)
    }

    // -- Lane cars-2b (2026-12-18): how a stand-in ended and what a long
    // gray one waited for. --

    /// StandInEnd `aux` bits 8..11 of a HELD end: how the fill-complete hold
    /// ended ([`END_HOW`] names them). 0: a look found it settled or capped.
    pub const END_HOW_SHIFT: u16 = 8;
    /// Released at its cap by the per-frame sweep: no look came
    /// (`MUD_FILL_HOLD_CAP_RELEASE`).
    pub const END_SWEPT: u16 = 1;
    /// Another whole upload of the slot came first (the hold was moot).
    pub const END_SUPERSEDED: u16 = 2;
    /// Its next look found other memory there, or came long after: let go.
    pub const END_LEFT: u16 = 3;
    /// The names of [`END_SWEPT`] and the others, by value (0: by a look).
    pub const END_HOW: [&str; 4] = ["released by a look", "released at the cap with no look", "another upload came first", "let go (other memory, or no look for long)"];

    /// The END_HOW value of a StandInEnd's `aux`. Pure.
    pub const fn end_how(aux: u16) -> u16 {
        aux >> END_HOW_SHIFT & 0xF
    }

    /// Event code (lane cars, 110): the census saw a gray stand-in still
    /// shown past 2 s; payload `[slot, wait, address, age_ms]`, `wait` one
    /// of [`WAITS`]' places. Once per stand-in.
    pub const GRAY_WAIT_CODE: u16 = 110;
    /// What a long gray stand-in waits for (`wait` of [`GRAY_WAIT_CODE`]).
    pub const WAITS: [&str; 8] = [
        "not known",
        "the title's record there is no view any more (freed: nothing draws it)",
        "a view of something other than a placed texture",
        "its memory, none of it mapped (streamed out or not in yet)",
        "the rest of its memory (mapped in part)",
        "the texture pass (in its queue)",
        "a flip on its way",
        "the draw that reads it through a table",
    ];
    /// `wait`: mapped whole, in no queue, no flip, no table's: nothing will
    /// make it (`MUD_GRAY_REQUEUE=1` puts it back in the queue).
    pub const WAIT_NOTHING: u64 = 8;
    /// The name of `wait`. Pure.
    pub fn wait_name(wait: u64) -> &'static str {
        if wait == WAIT_NOTHING {
            "nothing (mapped whole, in no queue: the write did not queue it)"
        } else {
            WAITS.get(wait as usize).copied().unwrap_or("not known")
        }
    }
}

/// DataStand `aux` bits (2026-12-18): why data views were left null since
/// the last tally.
pub mod data_stand {
    /// `MUD_DATA_STAND=0`.
    pub const OFF: u16 = 1 << 0;
    /// A format with no stand-in (depth, typeless, block-compressed).
    pub const FORMAT: u16 = 1 << 1;
    /// A dimension with no stand-in (multisampled, buffer).
    pub const DIMENSION: u16 = 1 << 2;
    /// The stand-in texture could not be made.
    pub const UNMADE: u16 = 1 << 3;
    /// The reasons' names, by bit.
    pub const NAMES: [&str; 4] = ["switch off", "no stand-in for the format", "no stand-in for the dimension", "not made"];
}

/// SlotShownOther `kin` (p3): what the texture shown has to do with the one asked for.
pub mod kin {
    /// A view of the same placed texture, its bytes another's now (kept by
    /// the data or previous-texture rules).
    pub const SAME: u64 = 0;
    /// The same texture placed elsewhere.
    pub const MOVED: u64 = 1;
    /// The same format and shape in another size.
    pub const SIZED: u64 = 2;
    /// Another texture of the same dimension.
    pub const OTHER: u64 = 3;
    /// A view no shader that reads the one can read.
    pub const NONE: u64 = 4;
}

/// LockHold `kind` (p2).
pub mod lock {
    pub const HELD: u64 = 0;
    pub const WAITED: u64 = 1;
    pub const CALL: u64 = 2;
}

/// DsAnomaly `what` (p3).
pub mod ds {
    /// The staging buffer had no room: reads waited `us` for it.
    pub const STAGING_STARVED: u64 = 1;
    /// A status entry was written `us` after its enqueue.
    pub const STATUS_SLOW: u64 = 2;
}

/// WindowToBus `why` (p1).
pub mod window {
    /// The card at the windows' line of its budget.
    pub const AT_LINE: u64 = 0;
    /// The windows there at their most.
    pub const AT_MOST: u64 = 1;
    /// Not placed (the card not ready, placements off, no buffer made).
    pub const OTHER: u64 = 2;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sixteen_bit_lanes_saturate_and_round_trip() {
        let w = pack_u16x4(976, 400, 70_000, NONE16);
        assert_eq!(unpack_u16x4(w), [976, 400, 0xFFFF, NONE16]);
        assert_eq!(unpack_u16x4(pack_u16x4(0, 1, 2, 3)), [0, 1, 2, 3]);
        assert_eq!(unpack_u32x2(pack_u32x2(7, u64::MAX)), [7, 0xFFFF_FFFF]);
    }

    #[test]
    fn aux_codes_round_trip() {
        let aux = late_aux(0b1000_0001, CHECK_UNSTEADY, true);
        assert_eq!(unpack_late_aux(aux), (0b1000_0001, CHECK_UNSTEADY, true));
        assert_eq!(aux & crate::AUX_NOTE, 0, "never the note bit");
        assert_eq!(unpack_late_aux(late_aux(4, 2, false)), (4, 2, false));
        assert_eq!(marked_aux(3, 5) >> 8, 5);
        assert_eq!(marked_aux(0xFF, 0x7F) & crate::AUX_NOTE, 0);
    }

    #[test]
    fn keys_and_shapes_hash_stably() {
        assert_eq!(hex_key("00ff00ff00ff00ff0123456789abcdef"), 0x00ff_00ff_00ff_00ff);
        assert_eq!(hex_key("zz"), 0);
        assert_eq!(hex_key("1f"), 0x1f);
        // FNV-1a of "a" is a known value.
        assert_eq!(fnv64(&[b"a"]), 0xaf63_dc4c_8601_ec8c);
        assert_ne!(fnv64(&[b"ab", b"c"]), fnv64(&[b"a", b"bc"]), "parts are kept apart");
    }
}
