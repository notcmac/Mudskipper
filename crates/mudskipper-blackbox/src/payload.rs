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

/// The learning plan's events (2026-12-23, plan §7, binding): one plain
/// struct per event kind, with `event()` (the `aux` and the four words, for
/// [`crate::event_with`]) and `of()` (back from a recorded [`EventRec`]).
/// Both are pure and shared by the engine (it packs) and the detectors (they
/// unpack), so the layouts never drift between the two.
///
/// Every count saturates in its lane ([`pack_u16x4`], [`pack_u32x2`],
/// [`pack_u8x8`], [`pack_u12x5`]); every code saturates at its field's top.
/// No `aux` layout uses bit 15 ([`crate::AUX_NOTE`], the black box's own).
/// A program is named by `program` = [`hex_key`] of its hash and the event's
/// `text` = its interned hash, as event 890 does. Times are µs unless named
/// `_x10` (µs ×10), `ns`, or `ms`. Privacy: counts only; no position, cell
/// id, store key, file name or learned value is ever a field.
pub mod learning {
    use super::{pack_u16x4, pack_u32x2, unpack_u16x4, unpack_u32x2};
    use crate::schema::{EventKind, EventRec};

    /// Eight values of 8 bits each (saturating at 255) in one word, `v[0]` lowest.
    pub const fn pack_u8x8(v: [u64; 8]) -> u64 {
        let mut w = 0;
        let mut i = 0;
        while i < 8 {
            let x = if v[i] > 0xFF { 0xFF } else { v[i] };
            w |= x << (8 * i);
            i += 1;
        }
        w
    }

    /// [`pack_u8x8`]'s eight values.
    pub const fn unpack_u8x8(w: u64) -> [u64; 8] {
        let mut v = [0; 8];
        let mut i = 0;
        while i < 8 {
            v[i] = w >> (8 * i) & 0xFF;
            i += 1;
        }
        v
    }

    /// Five values of 12 bits each (saturating at 4,095) in one word, `v[0]` lowest.
    pub const fn pack_u12x5(v: [u64; 5]) -> u64 {
        let mut w = 0;
        let mut i = 0;
        while i < 5 {
            let x = if v[i] > 0xFFF { 0xFFF } else { v[i] };
            w |= x << (12 * i);
            i += 1;
        }
        w
    }

    /// [`pack_u12x5`]'s five values.
    pub const fn unpack_u12x5(w: u64) -> [u64; 5] {
        let mut v = [0; 5];
        let mut i = 0;
        while i < 5 {
            v[i] = w >> (12 * i) & 0xFFF;
            i += 1;
        }
        v
    }

    /// `v` in `aux` bits `shift..shift + width`, saturating at the field's top.
    const fn put(v: u64, shift: u32, width: u32) -> u16 {
        let top = (1u64 << width) - 1;
        ((if v > top { top } else { v }) << shift) as u16
    }

    /// `aux` bits `shift..shift + width`.
    const fn get(aux: u16, shift: u32, width: u32) -> u8 {
        (aux >> shift & ((1u16 << width) - 1)) as u8
    }

    const fn flag(on: bool, bit: u32) -> u16 {
        (on as u16) << bit
    }

    const fn has(aux: u16, bit: u32) -> bool {
        aux >> bit & 1 != 0
    }

    /// "None" in a 64-bit offset word.
    pub const NO_OFFSET: u64 = u64::MAX;

    /// The "draw (pixel program)" bit of the pixel tuning (plan §5b, design-px §7): the same
    /// `aux` bit in every TUNING kind (862-869, 875-881), so a detector tests one bit. The plan
    /// wrote bit 15, which is the black box's own note bit ([`crate::AUX_NOTE`]); bit 14 is the
    /// highest bit free in every one of those layouts (`every_tuning_aux_leaves_the_draw_bit_free`).
    pub const AUX_DRAW: u16 = 1 << DRAW_BIT;
    const DRAW_BIT: u32 = 14;

    /// `aux` with the draw bit set for a pixel program: for the TUNING kinds whose struct has no
    /// `draw` field of its own (862, 863, 864, 866, 875-877).
    pub const fn with_draw(aux: u16, draw: bool) -> u16 {
        aux | flag(draw, DRAW_BIT)
    }

    /// Whether a TUNING event is about a pixel program (a draw).
    pub const fn is_draw(aux: u16) -> bool {
        has(aux, DRAW_BIT)
    }

    /// The knob kinds of 862 and 863 (4 bits).
    pub mod knob {
        /// The original kept.
        pub const ORIGINAL: u8 = 0;
        pub const SPLIT_JOINS: u8 = 1;
        /// The declared wave (value 0 = 64 lanes, 1 = 32).
        pub const WAVE: u8 = 2;
        pub const LDS_MEET_ALL: u8 = 3;
        /// Put off on both makers (the emitter has no loop metadata); the code stays claimed.
        pub const LOOP_UNROLL_HINT: u8 = 4;
        /// Group memory floor / waves a unit (value 0 none, 1 = 8, 2 = 12, 3 = 16).
        pub const WAVES_PER_UNIT: u8 = 5;
        /// A replacement folder (value: its index in the replacement list).
        pub const REPLACEMENT: u8 = 6;
        /// C1's learned constants.
        pub const CONST_LEARN: u8 = 7;
        /// C2's trim.
        pub const LDS_TRIM: u8 = 8;
        /// An engine-wide switch duel ("Tune my PC").
        pub const SWITCH: u8 = 9;
        /// Several knobs at once (the event's text names them).
        pub const SEVERAL: u8 = 10;
        /// One of the translator's pass knobs (the engine's `cmac_shader` tune `KIND_PASS`).
        pub const PASS: u8 = 11;
        /// The pixel tuning's pass set (plan §5b, B1 additions; compute too): the engine's
        /// `KIND_OPT_SET`. The plan's "kind 10" was already `SEVERAL`'s code and 11 the pass
        /// knobs', so it is 12.
        pub const OPT_SET: u8 = 12;
        /// inline_v2's graphics form for one program (optional, plan §5b).
        pub const INLINE_FORM: u8 = 13;
        /// 2026-12-28 (to-do 11). A translator part's form for one program (half forms, guard
        /// selects, overhaul transforms, one exit, uniform reads): the engine's `KIND_PART`.
        pub const PART: u8 = 14;
        /// Their names, by code.
        pub const NAMES: [&str; 15] = [
            "original",
            "split joins",
            "wave",
            "LDS meet all",
            "loop unroll hint",
            "waves per unit",
            "replacement",
            "learned constants",
            "LDS trim",
            "switch",
            "several knobs",
            "translator pass",
            "pass set",
            "inline form",
            "translator part form",
        ];
    }

    /// 862 `tuning_choice` (B5).
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct TuningChoice {
        /// [`knob`] code (aux bits 0-3) and its value index (bits 4-7).
        pub knob: u8,
        pub value: u8,
        /// From a starting pack (bit 8).
        pub from_pack: bool,
        /// Loaded at start, not decided this run (bit 9).
        pub loaded: bool,
        /// The whole-frame check confirmed it (bit 10).
        pub frame_checked: bool,
        /// An NVIDIA card (bit 11).
        pub nvidia: bool,
        pub program: u64,
        /// Median µs ×10 a frame: the original's and the chosen one's.
        pub original_us_x10: u64,
        pub chosen_us_x10: u64,
        /// Proof: compares passed, scenes, runs, duel frames a side.
        pub compares: u64,
        pub scenes: u64,
        pub runs: u64,
        pub duel_frames: u64,
        /// The variant's MAD µs ×10 and the margin over the spread ×10.
        pub mad_us_x10: u64,
        pub margin_x10: u64,
    }

    impl TuningChoice {
        pub const KIND: EventKind = EventKind::TuningChoice;
        pub fn event(&self) -> (u16, [u64; 4]) {
            let aux = put(self.knob as u64, 0, 4)
                | put(self.value as u64, 4, 4)
                | flag(self.from_pack, 8)
                | flag(self.loaded, 9)
                | flag(self.frame_checked, 10)
                | flag(self.nvidia, 11);
            (
                aux,
                [
                    self.program,
                    pack_u32x2(self.original_us_x10, self.chosen_us_x10),
                    pack_u16x4(self.compares, self.scenes, self.runs, self.duel_frames),
                    pack_u32x2(self.mad_us_x10, self.margin_x10),
                ],
            )
        }
        pub fn of(e: &EventRec) -> Self {
            let [original_us_x10, chosen_us_x10] = unpack_u32x2(e.p[1]);
            let [compares, scenes, runs, duel_frames] = unpack_u16x4(e.p[2]);
            let [mad_us_x10, margin_x10] = unpack_u32x2(e.p[3]);
            Self {
                knob: get(e.aux, 0, 4),
                value: get(e.aux, 4, 4),
                from_pack: has(e.aux, 8),
                loaded: has(e.aux, 9),
                frame_checked: has(e.aux, 10),
                nvidia: has(e.aux, 11),
                program: e.p[0],
                original_us_x10,
                chosen_us_x10,
                compares,
                scenes,
                runs,
                duel_frames,
                mad_us_x10,
                margin_x10,
            }
        }
    }

    /// 863's reasons (aux bits 8-11).
    pub mod reject {
        /// Different from the original (B3).
        pub const DIFFERENT: u8 = 1;
        /// Slower, or a tie.
        pub const SLOWER: u8 = 2;
        /// A crash (the crash watch).
        pub const CRASH: u8 = 3;
        /// Refused: its inputs differ from the original's.
        pub const INPUTS_DIFFER: u8 = 4;
        /// The card's memory budget.
        pub const MEMORY: u8 = 5;
        /// The whole-frame check failed.
        pub const FRAME_CHECK: u8 = 6;
        /// Guard misses (C1).
        pub const GUARD_MISSES: u8 = 7;
        /// Translation or validation failed.
        pub const TRANSLATION: u8 = 8;
        /// Not checkable (atomics, global coherence).
        pub const NOT_CHECKABLE: u8 = 9;
        /// A pixel variant's form or signatures differ from the original's (B2g's identity rows).
        pub const FORM_DIFFERS: u8 = 10;
        /// Not checkable as a draw (B3g's refusals: multisampling, depth written, ...).
        pub const NOT_A_CHECKABLE_DRAW: u8 = 11;
        /// Their names, by code (0: none).
        pub const NAMES: [&str; 12] = [
            "none",
            "different",
            "slower or a tie",
            "a crash",
            "inputs differ",
            "card memory budget",
            "the whole-frame check failed",
            "guard misses",
            "translation or validation failed",
            "not checkable",
            "the form or signatures differ",
            "not checkable as a draw",
        ];
    }

    /// 863 `tuning_reject` (B5).
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct TuningReject {
        /// [`knob`] code (bits 0-3), value (4-7), [`reject`] reason (8-11).
        pub knob: u8,
        pub value: u8,
        pub reason: u8,
        /// The variant was in use when rejected (bit 12): a picture risk.
        pub in_use: bool,
        /// An NVIDIA card (bit 13).
        pub nvidia: bool,
        pub program: u64,
        /// First differing byte offset ([`NO_OFFSET`]: none).
        pub offset: u64,
        /// The output (UAV slot) that differed, the compares passed before it.
        pub output: u64,
        pub compares_before: u64,
        /// µs ×10: the original's, the variant's.
        pub original_us_x10: u64,
        pub variant_us_x10: u64,
    }

    impl TuningReject {
        pub const KIND: EventKind = EventKind::TuningReject;
        pub fn event(&self) -> (u16, [u64; 4]) {
            let aux = put(self.knob as u64, 0, 4)
                | put(self.value as u64, 4, 4)
                | put(self.reason as u64, 8, 4)
                | flag(self.in_use, 12)
                | flag(self.nvidia, 13);
            (
                aux,
                [
                    self.program,
                    self.offset,
                    pack_u32x2(self.output, self.compares_before),
                    pack_u32x2(self.original_us_x10, self.variant_us_x10),
                ],
            )
        }
        pub fn of(e: &EventRec) -> Self {
            let [output, compares_before] = unpack_u32x2(e.p[2]);
            let [original_us_x10, variant_us_x10] = unpack_u32x2(e.p[3]);
            Self {
                knob: get(e.aux, 0, 4),
                value: get(e.aux, 4, 4),
                reason: get(e.aux, 8, 4),
                in_use: has(e.aux, 12),
                nvidia: has(e.aux, 13),
                program: e.p[0],
                offset: e.p[1],
                output,
                compares_before,
                original_us_x10,
                variant_us_x10,
            }
        }
    }

    /// 864's reasons a specialized version was dropped (aux bits 1-4).
    pub const CONST_DROP_WHY: [&str; 7] = [
        "none",
        "guard misses",
        "the settings changed",
        "not faster",
        "different",
        "the learning ran out of scenes or runs",
        "refused by the policy: every learned field feeds float math",
    ];

    /// 864 `const_specialize` (C1). Counts only, never a learned value.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct ConstSpecialize {
        /// Adopted (bit 0), else dropped for [`CONST_DROP_WHY`] (bits 1-4).
        pub adopted: bool,
        pub why: u8,
        /// An NVIDIA card (bit 5).
        pub nvidia: bool,
        pub program: u64,
        /// Fields and bytes written in.
        pub fields: u64,
        pub bytes: u64,
        /// The translator's instruction count before and after.
        pub instructions_before: u64,
        pub instructions_after: u64,
        /// µs ×10: the original's, the specialized one's.
        pub original_us_x10: u64,
        pub specialized_us_x10: u64,
    }

    impl ConstSpecialize {
        pub const KIND: EventKind = EventKind::ConstSpecialize;
        pub fn event(&self) -> (u16, [u64; 4]) {
            let aux = flag(self.adopted, 0) | put(self.why as u64, 1, 4) | flag(self.nvidia, 5);
            (
                aux,
                [
                    self.program,
                    pack_u32x2(self.fields, self.bytes),
                    pack_u32x2(self.instructions_before, self.instructions_after),
                    pack_u32x2(self.original_us_x10, self.specialized_us_x10),
                ],
            )
        }
        pub fn of(e: &EventRec) -> Self {
            let [fields, bytes] = unpack_u32x2(e.p[1]);
            let [instructions_before, instructions_after] = unpack_u32x2(e.p[2]);
            let [original_us_x10, specialized_us_x10] = unpack_u32x2(e.p[3]);
            Self {
                adopted: has(e.aux, 0),
                why: get(e.aux, 1, 4),
                nvidia: has(e.aux, 5),
                program: e.p[0],
                fields,
                bytes,
                instructions_before,
                instructions_after,
                original_us_x10,
                specialized_us_x10,
            }
        }
    }

    /// 865 `lds_auto_trim` (C2), fresh translations only (a warm run shows about 0).
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct LdsAutoTrim {
        /// An AMD card (bit 0), an NVIDIA card (bit 1), every hot program translated (bit 2).
        pub amd: bool,
        pub nvidia: bool,
        pub all_hot: bool,
        /// Programs trimmed, programs with group memory looked at.
        pub trimmed: u64,
        pub examined: u64,
        /// KiB of group memory saved; programs kept whole (an index it could
        /// not bound, past the declaration, or escaping).
        pub kib_saved: u64,
        pub kept: u64,
        /// The top program's groups a unit before and after, the second's.
        pub top_before: u64,
        pub top_after: u64,
        pub second_before: u64,
        pub second_after: u64,
        /// [`hex_key`](super::hex_key) of the program with the largest gain.
        pub top: u64,
    }

    impl LdsAutoTrim {
        pub const KIND: EventKind = EventKind::LdsAutoTrim;
        pub fn event(&self) -> (u16, [u64; 4]) {
            let aux = flag(self.amd, 0) | flag(self.nvidia, 1) | flag(self.all_hot, 2);
            (
                aux,
                [
                    pack_u32x2(self.trimmed, self.examined),
                    pack_u32x2(self.kib_saved, self.kept),
                    pack_u16x4(self.top_before, self.top_after, self.second_before, self.second_after),
                    self.top,
                ],
            )
        }
        pub fn of(e: &EventRec) -> Self {
            let [trimmed, examined] = unpack_u32x2(e.p[0]);
            let [kib_saved, kept] = unpack_u32x2(e.p[1]);
            let [top_before, top_after, second_before, second_after] = unpack_u16x4(e.p[2]);
            Self {
                amd: has(e.aux, 0),
                nvidia: has(e.aux, 1),
                all_hot: has(e.aux, 2),
                trimmed,
                examined,
                kib_saved,
                kept,
                top_before,
                top_after,
                second_before,
                second_after,
                top: e.p[3],
            }
        }
    }

    /// 866's session kinds (aux bits 0-1).
    pub const SESSION_KINDS: [&str; 4] = ["not known", "quiet, in play", "Tune my PC", "the whole-frame confirming run"];
    /// 866's end reasons (aux bits 3-5).
    pub const SESSION_ENDS: [&str; 6] =
        ["not ended", "done", "the scene was not steady", "a menu or cutscene", "the run ended", "the crash watch"];

    /// 866 `tuning_session` (B5/B6), at a session's start and end.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct TuningSession {
        /// [`SESSION_KINDS`] (bits 0-1); the end (bit 2) and why ([`SESSION_ENDS`], bits 3-5).
        pub kind: u8,
        pub end: bool,
        pub ended_why: u8,
        /// The tune mode as 860 bits 54-55 hold it (bits 6-7): 0 not read, 1 `saved`, 2 `1`, 3 `session`.
        pub mode: u8,
        /// An NVIDIA card (bit 8).
        pub nvidia: bool,
        /// Hot list size, chosen, rejected, waiting.
        pub hot: u64,
        pub chosen: u64,
        pub rejected: u64,
        pub waiting: u64,
        /// [`hex_key`](super::hex_key) of the program under test (0: none).
        pub now: u64,
        /// Shadow checks run, card ms spent on them.
        pub checks: u64,
        pub check_ms: u64,
        /// Frames in the session.
        pub frames: u64,
    }

    impl TuningSession {
        pub const KIND: EventKind = EventKind::TuningSession;
        pub fn event(&self) -> (u16, [u64; 4]) {
            let aux = put(self.kind as u64, 0, 2)
                | flag(self.end, 2)
                | put(self.ended_why as u64, 3, 3)
                | put(self.mode as u64, 6, 2)
                | flag(self.nvidia, 8);
            (
                aux,
                [
                    pack_u16x4(self.hot, self.chosen, self.rejected, self.waiting),
                    self.now,
                    pack_u32x2(self.checks, self.check_ms),
                    self.frames,
                ],
            )
        }
        pub fn of(e: &EventRec) -> Self {
            let [hot, chosen, rejected, waiting] = unpack_u16x4(e.p[0]);
            let [checks, check_ms] = unpack_u32x2(e.p[2]);
            Self {
                kind: get(e.aux, 0, 2),
                end: has(e.aux, 2),
                ended_why: get(e.aux, 3, 3),
                mode: get(e.aux, 6, 2),
                nvidia: has(e.aux, 8),
                hot,
                chosen,
                rejected,
                waiting,
                now: e.p[1],
                checks,
                check_ms,
                frames: e.p[3],
            }
        }
    }

    /// 867's verdicts (aux bits 0-1).
    pub const CHECK_VERDICTS: [&str; 4] = ["checking", "proved", "different", "not checkable"];

    /// 867 `tuning_check` (B3), every 10 s for the program under test and at each verdict.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct TuningCheck {
        /// [`CHECK_VERDICTS`] (bits 0-1); B3's not-checkable code (bits 2-5); NVIDIA (bit 6);
        /// a replacement variant (bit 7, [`Self::replacement`]).
        pub verdict: u8,
        pub unchecked: u8,
        pub nvidia: bool,
        /// A pixel program's checks (bit 14, [`AUX_DRAW`]); of an indirect draw (bit 13). The
        /// compares then count draws.
        pub draw: bool,
        pub indirect: bool,
        /// A replacement variant's checks (bit 7; 2026-12-26, the AMD speed plan's p05-s3 twin:
        /// a hand build against the program's translation). False for every tuning variant.
        pub replacement: bool,
        pub program: u64,
        /// Compares that matched, that differed.
        pub matched: u64,
        pub differed: u64,
        /// Median card µs of one check (copies, variant, compare); of a restore.
        pub check_us: u64,
        pub restore_us: u64,
        /// Scenes seen, runs, the program's places (dispatch sites) covered and seen.
        pub scenes: u64,
        pub runs: u64,
        pub covered: u64,
        pub seen: u64,
    }

    impl TuningCheck {
        pub const KIND: EventKind = EventKind::TuningCheck;
        pub fn event(&self) -> (u16, [u64; 4]) {
            let aux = put(self.verdict as u64, 0, 2)
                | put(self.unchecked as u64, 2, 4)
                | flag(self.nvidia, 6)
                | flag(self.replacement, 7)
                | flag(self.indirect, 13)
                | flag(self.draw, DRAW_BIT);
            (
                aux,
                [
                    self.program,
                    pack_u32x2(self.matched, self.differed),
                    pack_u32x2(self.check_us, self.restore_us),
                    pack_u16x4(self.scenes, self.runs, self.covered, self.seen),
                ],
            )
        }
        pub fn of(e: &EventRec) -> Self {
            let [matched, differed] = unpack_u32x2(e.p[1]);
            let [check_us, restore_us] = unpack_u32x2(e.p[2]);
            let [scenes, runs, covered, seen] = unpack_u16x4(e.p[3]);
            Self {
                verdict: get(e.aux, 0, 2),
                unchecked: get(e.aux, 2, 4),
                nvidia: has(e.aux, 6),
                draw: has(e.aux, DRAW_BIT),
                indirect: has(e.aux, 13),
                replacement: has(e.aux, 7),
                program: e.p[0],
                matched,
                differed,
                check_us,
                restore_us,
                scenes,
                runs,
                covered,
                seen,
            }
        }
    }

    /// 868 `const_guard` (C1), each minute while a specialized version is in use. Counts only.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct ConstGuard {
        /// A setting changed in the minute (bit 0); an NVIDIA card (bit 1).
        pub setting_changed: bool,
        pub nvidia: bool,
        /// Guard checks in the minute (counted at submission).
        pub checks: u64,
        /// Misses (at submission), and those outside a settings change.
        pub misses: u64,
        pub misses_unexplained: u64,
        /// Guarded dispatches recorded both ways (on the recording threads), the most in one frame.
        pub doubles: u64,
        pub doubles_most: u64,
        /// Frames in the minute, guard µs in the minute.
        pub frames: u64,
        pub guard_us: u64,
    }

    impl ConstGuard {
        pub const KIND: EventKind = EventKind::ConstGuard;
        pub fn event(&self) -> (u16, [u64; 4]) {
            let aux = flag(self.setting_changed, 0) | flag(self.nvidia, 1);
            (
                aux,
                [
                    self.checks,
                    pack_u32x2(self.misses, self.misses_unexplained),
                    pack_u32x2(self.doubles, self.doubles_most),
                    pack_u32x2(self.frames, self.guard_us),
                ],
            )
        }
        pub fn of(e: &EventRec) -> Self {
            let [misses, misses_unexplained] = unpack_u32x2(e.p[1]);
            let [doubles, doubles_most] = unpack_u32x2(e.p[2]);
            let [frames, guard_us] = unpack_u32x2(e.p[3]);
            Self {
                setting_changed: has(e.aux, 0),
                nvidia: has(e.aux, 1),
                checks: e.p[0],
                misses,
                misses_unexplained,
                doubles,
                doubles_most,
                frames,
                guard_us,
            }
        }
    }

    /// 869's actions (aux bits 0-3).
    pub const SAFETY_WHAT: [&str; 11] = [
        "none",
        "an unclean end: the variant under test marked bad",
        "two unclean ends: tuning off",
        "the identity changed (card, driver, game build or translator): choices dropped, bad marks kept",
        "the saved choices could not be read: reset",
        "reset by the player",
        "a starting pack loaded",
        "loaded cleanly",
        // 2026-12-23 (review waves 0-2): the count is in `choices_dropped`.
        "records lost or damaged (a torn or cut file): dropped",
        "the tuning's files could not be written: saved choices only from here",
        "a newer build's file: left as it is, tuning off this run",
    ];

    /// 869 `tuning_safety` (B8), at start and on each crash-watch action.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct TuningSafety {
        /// [`SAFETY_WHAT`] (bits 0-3).
        pub what: u8,
        /// How the last run ended (bits 4-5): 0 not known (a first run), 1 clean, 2 unclean,
        /// 3 ended by the scene tool (a complete Benchmark flight; 2026-12-28, AMD's flights only).
        pub last_end: u8,
        /// Unclean ends in a row (bits 6-9, at most 15).
        pub unclean_in_row: u8,
        /// An NVIDIA card (bit 10).
        pub nvidia: bool,
        /// [`hex_key`](super::hex_key) of the marked program (0 none).
        pub program: u64,
        pub choices_kept: u64,
        pub choices_dropped: u64,
        pub bad_kept: u64,
        pub bad_dropped: u64,
        /// [`fnv64`](super::fnv64) of the identity.
        pub identity: u64,
    }

    impl TuningSafety {
        pub const KIND: EventKind = EventKind::TuningSafety;
        pub fn event(&self) -> (u16, [u64; 4]) {
            let aux = put(self.what as u64, 0, 4)
                | put(self.last_end as u64, 4, 2)
                | put(self.unclean_in_row as u64, 6, 4)
                | flag(self.nvidia, 10);
            (
                aux,
                [
                    self.program,
                    pack_u32x2(self.choices_kept, self.choices_dropped),
                    pack_u32x2(self.bad_kept, self.bad_dropped),
                    self.identity,
                ],
            )
        }
        pub fn of(e: &EventRec) -> Self {
            let [choices_kept, choices_dropped] = unpack_u32x2(e.p[1]);
            let [bad_kept, bad_dropped] = unpack_u32x2(e.p[2]);
            Self {
                what: get(e.aux, 0, 4),
                last_end: get(e.aux, 4, 2),
                unclean_in_row: get(e.aux, 6, 4),
                nvidia: has(e.aux, 10),
                program: e.p[0],
                choices_kept,
                choices_dropped,
                bad_kept,
                bad_dropped,
                identity: e.p[3],
            }
        }
    }

    /// 875's per-knob outcome: not asked, done, refused.
    pub const APPLIED: [&str; 3] = ["not asked", "done", "refused"];

    /// 875 `tune_translate` (B1), one per tuned translation made.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct TuneTranslate {
        /// An AMD card (bit 0); the translation failed (bit 1).
        pub amd: bool,
        pub failed: bool,
        pub program: u64,
        /// The knob vector as B1 packs it (opaque here).
        pub knobs: u64,
        /// [`APPLIED`] for the declared wave; the 32-lane form taken (0 none, else B1's form code + 1);
        /// [`APPLIED`] for split joins; B1's refusal code (0 none).
        pub declared_wave: u64,
        pub wave32_form: u64,
        pub split_joins: u64,
        pub refusal: u64,
        /// Group memory dwords before and after the floor.
        pub lds_before: u64,
        pub lds_after: u64,
    }

    impl TuneTranslate {
        pub const KIND: EventKind = EventKind::TuneTranslate;
        pub fn event(&self) -> (u16, [u64; 4]) {
            (
                flag(self.amd, 0) | flag(self.failed, 1),
                [
                    self.program,
                    self.knobs,
                    pack_u16x4(self.declared_wave, self.wave32_form, self.split_joins, self.refusal),
                    pack_u32x2(self.lds_before, self.lds_after),
                ],
            )
        }
        pub fn of(e: &EventRec) -> Self {
            let [declared_wave, wave32_form, split_joins, refusal] = unpack_u16x4(e.p[2]);
            let [lds_before, lds_after] = unpack_u32x2(e.p[3]);
            Self {
                amd: has(e.aux, 0),
                failed: has(e.aux, 1),
                program: e.p[0],
                knobs: e.p[1],
                declared_wave,
                wave32_form,
                split_joins,
                refusal,
                lds_before,
                lds_after,
            }
        }
    }

    /// 876's refusal reasons, in the order of its `refused` lanes.
    pub const SIBLING_REFUSALS: [&str; 8] =
        ["inputs differ", "the same as the original", "lean form", "pipeline", "memory", "capacity", "validation", "other"];

    /// 876 `tune_siblings` (B2), once at the end of the preparation.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct TuneSiblings {
        /// An AMD card (bit 0); an NVIDIA card with the part switched on (bit 1).
        pub amd: bool,
        pub nvidia_on: bool,
        /// Programs in the table, pipelines made, made late.
        pub programs: u64,
        pub made: u64,
        pub late: u64,
        /// Refusals by [`SIBLING_REFUSALS`] (each at most 255).
        pub refused: [u64; 8],
    }

    impl TuneSiblings {
        pub const KIND: EventKind = EventKind::TuneSiblings;
        pub fn event(&self) -> (u16, [u64; 4]) {
            (flag(self.amd, 0) | flag(self.nvidia_on, 1), [self.programs, self.made, self.late, pack_u8x8(self.refused)])
        }
        pub fn of(e: &EventRec) -> Self {
            Self {
                amd: has(e.aux, 0),
                nvidia_on: has(e.aux, 1),
                programs: e.p[0],
                made: e.p[1],
                late: e.p[2],
                refused: unpack_u8x8(e.p[3]),
            }
        }
    }

    /// 877's reasons.
    pub const SLOT_REASONS: [&str; 5] = ["a duel", "chosen at start", "marked bad", "the crash watch", "tuning off"];

    /// 877 `tune_slot` (B2), each slot change.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct TuneSlot {
        pub program: u64,
        /// The slot before and after (0 the original).
        pub from: u64,
        pub to: u64,
        pub frame: u64,
        /// [`SLOT_REASONS`].
        pub reason: u64,
    }

    impl TuneSlot {
        pub const KIND: EventKind = EventKind::TuneSlot;
        pub fn event(&self) -> (u16, [u64; 4]) {
            (0, [self.program, pack_u32x2(self.from, self.to), self.frame, self.reason])
        }
        pub fn of(e: &EventRec) -> Self {
            let [from, to] = unpack_u32x2(e.p[1]);
            Self { program: e.p[0], from, to, frame: e.p[2], reason: e.p[3] }
        }
    }

    /// 878 `tuning_check_cost` (B3), each minute while checking.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct TuningCheckCost {
        /// Checks run, copies made.
        pub checks: u64,
        pub copies: u64,
        /// Refused: a layout, too big for the root, too big for the table, the arena.
        pub refused_layout: u64,
        pub too_big_root: u64,
        pub too_big_table: u64,
        pub refused_arena: u64,
        pub mib_copied: u64,
        /// Checks that could not finish.
        pub lost: u64,
        /// The draws' refusals (plan §5b, B3g; each at most 255): multisampled targets, a
        /// writable depth or stencil, an open query, the depth twin's pass state, rectangles
        /// expanded on the processor, a pixel output among an indirect draw's arguments, and
        /// the rest (a quad mask variant, tiles, mesh, Beer RR, the shown target's hooks); and
        /// the draw checks run. In the high halves of `p[2]` and `p[3]`, so an older 878 (whose
        /// MiB and lost counts never reach 2^32) reads 0 there.
        pub draw_msaa: u64,
        pub draw_depth_write: u64,
        pub draw_open_query: u64,
        pub draw_twin_state: u64,
        pub draw_expanded_rects: u64,
        pub draw_args_written: u64,
        pub draw_other: u64,
        pub draw_checks: u64,
    }

    impl TuningCheckCost {
        pub const KIND: EventKind = EventKind::TuningCheckCost;
        pub fn event(&self) -> (u16, [u64; 4]) {
            (
                0,
                [
                    pack_u32x2(self.checks, self.copies),
                    pack_u16x4(self.refused_layout, self.too_big_root, self.too_big_table, self.refused_arena),
                    pack_u32x2(
                        self.mib_copied,
                        pack_u8x8([self.draw_twin_state, self.draw_expanded_rects, self.draw_args_written, self.draw_other, 0, 0, 0, 0]),
                    ),
                    pack_u32x2(
                        self.lost,
                        pack_u8x8([self.draw_msaa, self.draw_depth_write, self.draw_open_query, self.draw_checks, 0, 0, 0, 0]),
                    ),
                ],
            )
        }
        pub fn of(e: &EventRec) -> Self {
            let [checks, copies] = unpack_u32x2(e.p[0]);
            let [refused_layout, too_big_root, too_big_table, refused_arena] = unpack_u16x4(e.p[1]);
            let [mib_copied, high2] = unpack_u32x2(e.p[2]);
            let [lost, high3] = unpack_u32x2(e.p[3]);
            let [draw_twin_state, draw_expanded_rects, draw_args_written, draw_other, ..] = unpack_u8x8(high2);
            let [draw_msaa, draw_depth_write, draw_open_query, draw_checks, ..] = unpack_u8x8(high3);
            Self {
                checks,
                copies,
                refused_layout,
                too_big_root,
                too_big_table,
                refused_arena,
                mib_copied,
                lost,
                draw_msaa,
                draw_depth_write,
                draw_open_query,
                draw_twin_state,
                draw_expanded_rects,
                draw_args_written,
                draw_other,
                draw_checks,
            }
        }
    }

    /// 879's results (aux bits 0-3; 5 and above: aborted), every code the duel writes.
    pub const DUEL_RESULTS: [&str; 9] = [
        "faster",
        "nominated",
        "not faster",
        "slower",
        "inconclusive",
        "aborted: a difference",
        "aborted: a crash",
        "aborted: too many frames dropped",
        "stopped",
    ];

    /// 879 `tuning_duel` (B4), each finished duel.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct TuningDuel {
        /// [`DUEL_RESULTS`] (bits 0-3); the variant's slot (bits 4-5); an A/A check (bit 6).
        pub result: u8,
        pub variant: u8,
        /// The duel was an A/A check (the sibling a copy of the original).
        pub aa: bool,
        /// A pixel program's duel (bit 14, [`AUX_DRAW`]): its arms time draws.
        pub draw: bool,
        pub program: u64,
        /// The arms' median block ns: the original's, the variant's.
        pub a_ns: u64,
        pub b_ns: u64,
        /// The ratio ×10,000 and its standard error ×100,000.
        pub ratio_x1e4: u64,
        pub se_x1e5: u64,
        /// Quads, frames an arm.
        pub quads: u64,
        pub frames: u64,
    }

    impl TuningDuel {
        pub const KIND: EventKind = EventKind::TuningDuel;
        pub fn event(&self) -> (u16, [u64; 4]) {
            (
                put(self.result as u64, 0, 4) | put(self.variant as u64, 4, 2) | flag(self.aa, 6) | flag(self.draw, DRAW_BIT),
                [
                    self.program,
                    pack_u32x2(self.a_ns, self.b_ns),
                    pack_u32x2(self.ratio_x1e4, self.se_x1e5),
                    pack_u32x2(self.quads, self.frames),
                ],
            )
        }
        pub fn of(e: &EventRec) -> Self {
            let [a_ns, b_ns] = unpack_u32x2(e.p[1]);
            let [ratio_x1e4, se_x1e5] = unpack_u32x2(e.p[2]);
            let [quads, frames] = unpack_u32x2(e.p[3]);
            Self {
                result: get(e.aux, 0, 4),
                variant: get(e.aux, 4, 2),
                aa: has(e.aux, 6),
                draw: has(e.aux, DRAW_BIT),
                program: e.p[0],
                a_ns,
                b_ns,
                ratio_x1e4,
                se_x1e5,
                quads,
                frames,
            }
        }
    }

    /// 880 `tuning_duel_drops` (B4), with each 879.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct TuningDuelDrops {
        /// The variant's slot (bits 0-1); a pixel program's duel (bit 14, [`AUX_DRAW`]).
        pub variant: u8,
        pub draw: bool,
        pub program: u64,
        pub incomplete: u64,
        pub spoiled: u64,
        pub repeated: u64,
        pub overflowed: u64,
        pub mixed: u64,
        pub queues_seen: u64,
        pub mad_x1e5: u64,
        /// The listing's pairs not taken on graphics binds since the listing began (its pool or a
        /// list's heap full; plan §5b, B4g). In the top 16 bits of `p[2]`, above the queues
        /// seen (a mask of at most 2 bits), so an older 880 reads 0 there.
        pub binds_full: u64,
    }

    impl TuningDuelDrops {
        pub const KIND: EventKind = EventKind::TuningDuelDrops;
        pub fn event(&self) -> (u16, [u64; 4]) {
            (
                put(self.variant as u64, 0, 2) | flag(self.draw, DRAW_BIT),
                [
                    self.program,
                    pack_u16x4(self.incomplete, self.spoiled, self.repeated, self.overflowed),
                    pack_u32x2(self.mixed, pack_u16x4(self.queues_seen, self.binds_full, 0, 0)),
                    self.mad_x1e5,
                ],
            )
        }
        pub fn of(e: &EventRec) -> Self {
            let [incomplete, spoiled, repeated, overflowed] = unpack_u16x4(e.p[1]);
            let [mixed, high] = unpack_u32x2(e.p[2]);
            let [queues_seen, binds_full, _, _] = unpack_u16x4(high);
            Self {
                variant: get(e.aux, 0, 2),
                draw: has(e.aux, DRAW_BIT),
                binds_full,
                program: e.p[0],
                incomplete,
                spoiled,
                repeated,
                overflowed,
                mixed,
                queues_seen,
                mad_x1e5: e.p[3],
            }
        }
    }

    /// 881's results (aux bits 0-1).
    pub const CONFIRM_RESULTS: [&str; 4] = ["kept", "dropped", "inconclusive", "postponed"];

    /// 881 `tuning_confirm` (B4), each finished whole-frame confirmation.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct TuningConfirm {
        /// [`CONFIRM_RESULTS`].
        pub result: u8,
        /// The frame's median µs ×10 without the winners and with them.
        pub without_us_x10: u64,
        pub with_us_x10: u64,
        pub ratio_x1e4: u64,
        pub quads: u64,
        /// Programs kept, dropped.
        pub kept: u64,
        pub dropped: u64,
    }

    impl TuningConfirm {
        pub const KIND: EventKind = EventKind::TuningConfirm;
        pub fn event(&self) -> (u16, [u64; 4]) {
            (
                put(self.result as u64, 0, 2),
                [
                    self.without_us_x10,
                    self.with_us_x10,
                    pack_u32x2(self.ratio_x1e4, self.quads),
                    pack_u32x2(self.kept, self.dropped),
                ],
            )
        }
        pub fn of(e: &EventRec) -> Self {
            let [ratio_x1e4, quads] = unpack_u32x2(e.p[2]);
            let [kept, dropped] = unpack_u32x2(e.p[3]);
            Self {
                result: get(e.aux, 0, 2),
                without_us_x10: e.p[0],
                with_us_x10: e.p[1],
                ratio_x1e4,
                quads,
                kept,
                dropped,
            }
        }
    }

    /// 897 `stream_at_hitch` (Phase 0): a hitch, a slow frame or a control frame.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct StreamAtHitch {
        /// aux: an AMD card (bit 0), library on (1), loading ahead on (2), the title's thread
        /// waited at a Submit or for queue room (3), a control sample (4), a slow frame, not a
        /// hitch (5), the title's polls not followed in this run (6: `CMAC_DSTORAGE_BARRIER_PRIO=0`,
        /// so the polled wait reads 0), the title-polled wait in 4 ms steps, at most 63 (bits 8-13).
        pub amd: bool,
        pub library: bool,
        pub prefetch: bool,
        pub title_waited: bool,
        pub control: bool,
        pub slow: bool,
        pub polls_untracked: bool,
        pub polled_wait_4ms: u8,
        /// Reads finished in the frame that took 50 ms or more from submit; reads started in
        /// the frame that waited 50 ms or more for a worker; waiting and running at the present.
        pub late_finished: u64,
        pub late_started: u64,
        pub waiting: u64,
        pub running: u64,
        /// The oldest waiting read's age at the present; the longest finished, submit to done.
        pub oldest_waiting_us: u64,
        pub longest_finished_us: u64,
        /// Unpacking (inflate + BCPack) µs on the workers; rearranging (detile) µs on the CPU.
        pub unpack_us: u64,
        pub detile_us: u64,
        /// Served in the frame: warm-set hits, store hits, decoded, in-memory cache hits.
        pub warm: u64,
        pub store: u64,
        pub decoded: u64,
        pub memory: u64,
    }

    impl StreamAtHitch {
        pub const KIND: EventKind = EventKind::StreamAtHitch;
        pub fn event(&self) -> (u16, [u64; 4]) {
            let aux = flag(self.amd, 0)
                | flag(self.library, 1)
                | flag(self.prefetch, 2)
                | flag(self.title_waited, 3)
                | flag(self.control, 4)
                | flag(self.slow, 5)
                | flag(self.polls_untracked, 6)
                | put(self.polled_wait_4ms as u64, 8, 6);
            (
                aux,
                [
                    pack_u16x4(self.late_finished, self.late_started, self.waiting, self.running),
                    pack_u32x2(self.oldest_waiting_us, self.longest_finished_us),
                    pack_u32x2(self.unpack_us, self.detile_us),
                    pack_u16x4(self.warm, self.store, self.decoded, self.memory),
                ],
            )
        }
        pub fn of(e: &EventRec) -> Self {
            let [late_finished, late_started, waiting, running] = unpack_u16x4(e.p[0]);
            let [oldest_waiting_us, longest_finished_us] = unpack_u32x2(e.p[1]);
            let [unpack_us, detile_us] = unpack_u32x2(e.p[2]);
            let [warm, store, decoded, memory] = unpack_u16x4(e.p[3]);
            Self {
                amd: has(e.aux, 0),
                library: has(e.aux, 1),
                prefetch: has(e.aux, 2),
                title_waited: has(e.aux, 3),
                control: has(e.aux, 4),
                slow: has(e.aux, 5),
                polls_untracked: has(e.aux, 6),
                polled_wait_4ms: get(e.aux, 8, 6),
                late_finished,
                late_started,
                waiting,
                running,
                oldest_waiting_us,
                longest_finished_us,
                unpack_us,
                detile_us,
                warm,
                store,
                decoded,
                memory,
            }
        }
    }

    /// 898 `library_minute` (A1; Phase 0 fills the first two words).
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct LibraryMinute {
        /// aux: AMD (bit 0), the library on (1), at the cap (2), not writing (3), the identity
        /// changed this run (4), PC-layout records on (5), the drive's reserve (not the cap)
        /// stopped the store (6; then 2 is clear), the store's state (bits 8-9: 0 off, 1 being
        /// read, 2 ready, 3 failed).
        pub amd: bool,
        pub library: bool,
        pub at_cap: bool,
        pub not_writing: bool,
        pub identity_changed: bool,
        pub pc_layout: bool,
        pub drive_full: bool,
        pub state: u8,
        /// Store hits and misses in the minute.
        pub hits: u64,
        pub misses: u64,
        /// Entries and MiB of live data now.
        pub entries: u64,
        pub mib: u64,
        /// PC-layout hits in the minute, rearranging ms saved ×10 (0 until A2).
        pub pc_hits: u64,
        pub pc_saved_ms_x10: u64,
        /// Hit ‰ this run so far, the last run, the run before; the run counter.
        pub hit_permille: u64,
        pub hit_permille_last: u64,
        pub hit_permille_before: u64,
        pub run: u64,
    }

    impl LibraryMinute {
        pub const KIND: EventKind = EventKind::LibraryMinute;
        pub fn event(&self) -> (u16, [u64; 4]) {
            let aux = flag(self.amd, 0)
                | flag(self.library, 1)
                | flag(self.at_cap, 2)
                | flag(self.not_writing, 3)
                | flag(self.identity_changed, 4)
                | flag(self.pc_layout, 5)
                | flag(self.drive_full, 6)
                | put(self.state as u64, 8, 2);
            (
                aux,
                [
                    pack_u32x2(self.hits, self.misses),
                    pack_u32x2(self.entries, self.mib),
                    pack_u32x2(self.pc_hits, self.pc_saved_ms_x10),
                    pack_u16x4(self.hit_permille, self.hit_permille_last, self.hit_permille_before, self.run),
                ],
            )
        }
        pub fn of(e: &EventRec) -> Self {
            let [hits, misses] = unpack_u32x2(e.p[0]);
            let [entries, mib] = unpack_u32x2(e.p[1]);
            let [pc_hits, pc_saved_ms_x10] = unpack_u32x2(e.p[2]);
            let [hit_permille, hit_permille_last, hit_permille_before, run] = unpack_u16x4(e.p[3]);
            Self {
                amd: has(e.aux, 0),
                library: has(e.aux, 1),
                at_cap: has(e.aux, 2),
                not_writing: has(e.aux, 3),
                identity_changed: has(e.aux, 4),
                pc_layout: has(e.aux, 5),
                drive_full: has(e.aux, 6),
                state: get(e.aux, 8, 2),
                hits,
                misses,
                entries,
                mib,
                pc_hits,
                pc_saved_ms_x10,
                hit_permille,
                hit_permille_last,
                hit_permille_before,
                run,
            }
        }
    }

    /// 899 `area_learned` (A3). Counts only: no position, no cell id, no key.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct AreaLearned {
        /// aux: the end-of-run fold (bit 0), loaded from disk (1), started fresh (2), decay
        /// applied this run (3), a cap trimmed cells (4), ring overrun (5), unplaced requests
        /// over 5% (6), the camera hook works on this build (7).
        pub last: bool,
        pub loaded: bool,
        pub fresh: bool,
        pub decayed: bool,
        pub capped: bool,
        pub overrun: bool,
        pub unplaced: bool,
        pub camera: bool,
        /// Cells known, cells visited this run.
        pub cells: u64,
        pub visited: u64,
        /// Keys over all cells, the most in one cell.
        pub keys: u64,
        pub keys_most: u64,
        /// KiB of the map's file, requests placed this run.
        pub file_kib: u64,
        pub placed: u64,
        /// Cell-to-cell moves this run, next-cell links known.
        pub moves: u64,
        pub links: u64,
    }

    impl AreaLearned {
        pub const KIND: EventKind = EventKind::AreaLearned;
        pub fn event(&self) -> (u16, [u64; 4]) {
            let aux = flag(self.last, 0)
                | flag(self.loaded, 1)
                | flag(self.fresh, 2)
                | flag(self.decayed, 3)
                | flag(self.capped, 4)
                | flag(self.overrun, 5)
                | flag(self.unplaced, 6)
                | flag(self.camera, 7);
            (
                aux,
                [
                    pack_u32x2(self.cells, self.visited),
                    pack_u32x2(self.keys, self.keys_most),
                    pack_u32x2(self.file_kib, self.placed),
                    pack_u32x2(self.moves, self.links),
                ],
            )
        }
        pub fn of(e: &EventRec) -> Self {
            let [cells, visited] = unpack_u32x2(e.p[0]);
            let [keys, keys_most] = unpack_u32x2(e.p[1]);
            let [file_kib, placed] = unpack_u32x2(e.p[2]);
            let [moves, links] = unpack_u32x2(e.p[3]);
            Self {
                last: has(e.aux, 0),
                loaded: has(e.aux, 1),
                fresh: has(e.aux, 2),
                decayed: has(e.aux, 3),
                capped: has(e.aux, 4),
                overrun: has(e.aux, 5),
                unplaced: has(e.aux, 6),
                camera: has(e.aux, 7),
                cells,
                visited,
                keys,
                keys_most,
                file_kib,
                placed,
                moves,
                links,
            }
        }
    }

    /// 900 `prefetch_minute` (A4), each minute and at the stop.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct PrefetchMinute {
        /// aux: the turn-down level (bits 0-1), the RAM tier's budget (bits 2-3: 0 none,
        /// 1 512 MB, 2 1 GB, 3 2 GB), an AMD card (bit 4).
        pub level: u8,
        pub tier: u8,
        pub amd: bool,
        pub warm_hits: u64,
        /// Store hits that were not warm.
        pub store_not_warm: u64,
        /// MiB read ahead; MiB dropped from the warm set never used (the waste).
        pub mib_read: u64,
        pub mib_waste: u64,
    }

    impl PrefetchMinute {
        pub const KIND: EventKind = EventKind::PrefetchMinute;
        pub fn event(&self) -> (u16, [u64; 4]) {
            (
                put(self.level as u64, 0, 2) | put(self.tier as u64, 2, 2) | flag(self.amd, 4),
                [self.warm_hits, self.store_not_warm, self.mib_read, self.mib_waste],
            )
        }
        pub fn of(e: &EventRec) -> Self {
            Self {
                level: get(e.aux, 0, 2),
                tier: get(e.aux, 2, 2),
                amd: has(e.aux, 4),
                warm_hits: e.p[0],
                store_not_warm: e.p[1],
                mib_read: e.p[2],
                mib_waste: e.p[3],
            }
        }
    }

    /// 901's actions (aux bits 0-3).
    pub const UPKEEP_WHAT: [&str; 10] = [
        "none",
        "evicted a batch",
        "compaction done",
        "compaction stopped (the game left the menu)",
        "a torn tail cut",
        "the identity changed: emptied",
        "reset by the player",
        "the player's cap lowered",
        "the drive's free space under the reserve",
        "space given back (holes punched)",
    ];

    /// 901 `library_upkeep` (A1), each upkeep action.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct LibraryUpkeep {
        /// [`UPKEEP_WHAT`].
        pub what: u8,
        /// Entries affected, entries after.
        pub entries: u64,
        pub entries_after: u64,
        /// MiB freed or copied, MiB after.
        pub mib: u64,
        pub mib_after: u64,
        /// Evictions: runs since the coldest kept entry was used, and its uses.
        pub coldest_runs: u64,
        pub coldest_uses: u64,
        /// How long it took.
        pub ms: u64,
    }

    impl LibraryUpkeep {
        pub const KIND: EventKind = EventKind::LibraryUpkeep;
        pub fn event(&self) -> (u16, [u64; 4]) {
            (
                put(self.what as u64, 0, 4),
                [
                    pack_u32x2(self.entries, self.entries_after),
                    pack_u32x2(self.mib, self.mib_after),
                    pack_u32x2(self.coldest_runs, self.coldest_uses),
                    self.ms,
                ],
            )
        }
        pub fn of(e: &EventRec) -> Self {
            let [entries, entries_after] = unpack_u32x2(e.p[0]);
            let [mib, mib_after] = unpack_u32x2(e.p[1]);
            let [coldest_runs, coldest_uses] = unpack_u32x2(e.p[2]);
            Self { what: get(e.aux, 0, 4), entries, entries_after, mib, mib_after, coldest_runs, coldest_uses, ms: e.p[3] }
        }
    }

    /// 902's pause reasons, in the order of its `pauses` lanes.
    pub const PREFETCH_PAUSES: [&str; 5] = ["no camera", "a card or RAM reserve", "a game read waiting", "pipeline preparation", "compaction"];

    /// 902 `prefetch_more` (A4), with each 900.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct PrefetchMore {
        /// Warm reads the game asked for first (raced), bad records.
        pub raced: u64,
        pub bad_records: u64,
        /// Pauses by [`PREFETCH_PAUSES`] (each at most 4,095).
        pub pauses: [u64; 5],
        /// MiB in the warm set now, its budget.
        pub set_mib: u64,
        pub budget_mib: u64,
        pub ticks: u64,
    }

    impl PrefetchMore {
        pub const KIND: EventKind = EventKind::PrefetchMore;
        pub fn event(&self) -> (u16, [u64; 4]) {
            (
                0,
                [
                    pack_u32x2(self.raced, self.bad_records),
                    pack_u12x5(self.pauses),
                    pack_u32x2(self.set_mib, self.budget_mib),
                    self.ticks,
                ],
            )
        }
        pub fn of(e: &EventRec) -> Self {
            let [raced, bad_records] = unpack_u32x2(e.p[0]);
            let [set_mib, budget_mib] = unpack_u32x2(e.p[2]);
            Self { raced, bad_records, pauses: unpack_u12x5(e.p[1]), set_mib, budget_mib, ticks: e.p[3] }
        }
    }

    /// 903 `stream_cost_minute` (Phase 0), each minute: the Gate 0 "30%" test's record.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct StreamCostMinute {
        /// The workers' busy share in ‰ (aux holds ‰ / 4; `of` gives it back in 4 ‰ steps).
        pub busy_permille: u64,
        pub reads: u64,
        pub late: u64,
        /// ‰ of the late reads' summed submit-to-done time: in the queue, reading (read +
        /// store), decoding (inflate + unpack), rearranging (detile).
        pub queue_permille: u64,
        pub read_permille: u64,
        pub decode_permille: u64,
        pub detile_permille: u64,
        /// Submit to done, p50 and p99 µs.
        pub p50_us: u64,
        pub p99_us: u64,
        /// MiB rearranged on the CPU, ms rearranging.
        pub detile_mib: u64,
        pub detile_ms: u64,
    }

    impl StreamCostMinute {
        pub const KIND: EventKind = EventKind::StreamCostMinute;
        pub fn event(&self) -> (u16, [u64; 4]) {
            (
                put(self.busy_permille / 4, 0, 8),
                [
                    pack_u32x2(self.reads, self.late),
                    pack_u16x4(self.queue_permille, self.read_permille, self.decode_permille, self.detile_permille),
                    pack_u32x2(self.p50_us, self.p99_us),
                    pack_u32x2(self.detile_mib, self.detile_ms),
                ],
            )
        }
        pub fn of(e: &EventRec) -> Self {
            let [reads, late] = unpack_u32x2(e.p[0]);
            let [queue_permille, read_permille, decode_permille, detile_permille] = unpack_u16x4(e.p[1]);
            let [p50_us, p99_us] = unpack_u32x2(e.p[2]);
            let [detile_mib, detile_ms] = unpack_u32x2(e.p[3]);
            Self {
                busy_permille: u64::from(get(e.aux, 0, 8)) * 4,
                reads,
                late,
                queue_permille,
                read_permille,
                decode_permille,
                detile_permille,
                p50_us,
                p99_us,
                detile_mib,
                detile_ms,
            }
        }
    }

    /// 904's reasons.
    pub const DETILED_OFF: [&str; 5] = ["not known", "the self-check differed", "a missing piece", "a storm of refusals", "the upload failed"];

    /// 904 `library_detiled_off` (A2), once, when the PC-layout copy turns itself off.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct LibraryDetiledOff {
        /// [`DETILED_OFF`].
        pub reason: u64,
        /// The first differing byte ([`NO_OFFSET`]: none).
        pub offset: u64,
        /// The mip level and array slice.
        pub level: u64,
        pub slice: u64,
        /// The host format (DXGI; 0 not known).
        pub format: u64,
    }

    impl LibraryDetiledOff {
        pub const KIND: EventKind = EventKind::LibraryDetiledOff;
        pub fn event(&self) -> (u16, [u64; 4]) {
            (0, [self.reason, self.offset, pack_u32x2(self.level, self.slice), self.format])
        }
        pub fn of(e: &EventRec) -> Self {
            let [level, slice] = unpack_u32x2(e.p[2]);
            Self { reason: e.p[0], offset: e.p[1], level, slice, format: e.p[3] }
        }
    }

    /// 905's `what` bits: the library, the tuning.
    pub const RESET_LIBRARY: u64 = 1;
    pub const RESET_TUNING: u64 = 2;
    /// 905's `by`.
    pub const RESET_BY: [&str; 4] = ["not known", "the launcher's button", "the command line", "an identity change"];

    /// 905 `learning_reset` (A1 reads A5's marker), at start after a reset.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct LearningReset {
        /// [`RESET_LIBRARY`] | [`RESET_TUNING`].
        pub what: u64,
        /// MiB removed, the learning's age in days, [`RESET_BY`].
        pub mib: u64,
        pub age_days: u64,
        pub by: u64,
    }

    impl LearningReset {
        pub const KIND: EventKind = EventKind::LearningReset;
        pub fn event(&self) -> (u16, [u64; 4]) {
            (0, [self.what, self.mib, self.age_days, self.by])
        }
        pub fn of(e: &EventRec) -> Self {
            Self { what: e.p[0], mib: e.p[1], age_days: e.p[2], by: e.p[3] }
        }
    }

    /// 906's `why`.
    pub const PREFETCH_WHY: [&str; 6] =
        ["on", "the library off", "asked off", "small RAM", "no camera on this build", "not AMD (NVIDIA: off until tested)"];

    /// 906 `prefetch_state` (A4), at start and on a change.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct PrefetchState {
        /// The RAM tier (aux bits 0-1, as 900's).
        pub tier: u8,
        /// [`PREFETCH_WHY`] (0: on).
        pub why: u64,
        pub budget_mib: u64,
        /// The last runs' hit ‰, newest first (at most 4).
        pub runs: [u64; 4],
        /// This run's number (A1's run counter).
        pub run: u64,
    }

    impl PrefetchState {
        pub const KIND: EventKind = EventKind::PrefetchState;
        pub fn event(&self) -> (u16, [u64; 4]) {
            let [a, b, c, d] = self.runs;
            (put(self.tier as u64, 0, 2), [self.why, self.budget_mib, pack_u16x4(a, b, c, d), self.run])
        }
        pub fn of(e: &EventRec) -> Self {
            Self { tier: get(e.aux, 0, 2), why: e.p[0], budget_mib: e.p[1], runs: unpack_u16x4(e.p[2]), run: e.p[3] }
        }
    }

    /// 480 `inflate_cache` as the CMAC engine fills it (Phase 0; the layout predates the plan).
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct InflateCache {
        /// `MUD_INFLATE_CACHE_BIG` on (bit 0; always off in the CMAC engine); nothing new kept (bit 1).
        pub big: bool,
        pub nothing_kept: bool,
        pub hits: u64,
        pub misses: u64,
        /// Misses a larger cache would have served; misses not kept.
        pub ghosts: u64,
        pub not_kept: u64,
        /// MB served, MB held now.
        pub mb_served: u64,
        pub mb_held: u64,
        /// Worker ms saved, ms a larger cache would have saved.
        pub ms_saved: u64,
        pub ms_larger: u64,
    }

    impl InflateCache {
        pub const KIND: EventKind = EventKind::InflateCache;
        pub fn event(&self) -> (u16, [u64; 4]) {
            (
                flag(self.big, 0) | flag(self.nothing_kept, 1),
                [
                    pack_u32x2(self.hits, self.misses),
                    pack_u32x2(self.ghosts, self.not_kept),
                    pack_u32x2(self.mb_served, self.mb_held),
                    pack_u32x2(self.ms_saved, self.ms_larger),
                ],
            )
        }
        pub fn of(e: &EventRec) -> Self {
            let [hits, misses] = unpack_u32x2(e.p[0]);
            let [ghosts, not_kept] = unpack_u32x2(e.p[1]);
            let [mb_served, mb_held] = unpack_u32x2(e.p[2]);
            let [ms_saved, ms_larger] = unpack_u32x2(e.p[3]);
            Self { big: has(e.aux, 0), nothing_kept: has(e.aux, 1), hits, misses, ghosts, not_kept, mb_served, mb_held, ms_saved, ms_larger }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::AUX_NOTE;

        /// A recorded event of `kind` with this payload.
        fn rec(kind: EventKind, (aux, p): (u16, [u64; 4])) -> EventRec {
            assert_eq!(aux & AUX_NOTE, 0, "{kind:?} never sets the note bit");
            EventRec { id: 1, kind: kind as u16, aux, p, ..Default::default() }
        }

        macro_rules! round_trip {
            ($($t:ident { $($f:ident: $v:expr),* $(,)? })*) => {$(
                let x = $t { $($f: $v),* };
                let e = rec($t::KIND, x.event());
                assert_eq!($t::of(&e), x, stringify!($t));
                // Every field set made a difference somewhere: nothing packed is lost.
                assert_ne!(x, $t::default(), stringify!($t));
            )*};
        }

        #[test]
        fn learning_payloads_round_trip() {
            round_trip! {
                TuningChoice { knob: knob::SEVERAL, value: 15, from_pack: true, loaded: true, frame_checked: true, nvidia: true,
                    program: 0x07c9_3bfb_77fe_cebb, original_us_x10: 1234, chosen_us_x10: 987, compares: 200, scenes: 3, runs: 2,
                    duel_frames: 1800, mad_us_x10: 12, margin_x10: 41 }
                TuningReject { knob: knob::WAVE, value: 1, reason: reject::NOT_CHECKABLE, in_use: true, nvidia: true, program: 7,
                    offset: NO_OFFSET, output: 3, compares_before: 199, original_us_x10: 50, variant_us_x10: 60 }
                ConstSpecialize { adopted: false, why: 6, nvidia: true, program: 9, fields: 4, bytes: 16, instructions_before: 900,
                    instructions_after: 850, original_us_x10: 300, specialized_us_x10: 280 }
                LdsAutoTrim { amd: true, nvidia: true, all_hot: true, trimmed: 12, examined: 40, kib_saved: 96, kept: 5,
                    top_before: 7, top_after: 12, second_before: 8, second_after: 10, top: u64::MAX }
                TuningSession { kind: 3, end: true, ended_why: 5, mode: 3, nvidia: true, hot: 24, chosen: 9, rejected: 6, waiting: 9,
                    now: 11, checks: 4000, check_ms: 900, frames: 54_000 }
                TuningCheck { verdict: 3, unchecked: 15, nvidia: true, draw: true, indirect: true, replacement: true, program: 2, matched: 200,
                    differed: 1, check_us: 450, restore_us: 80, scenes: 3, runs: 2, covered: 5, seen: 6 }
                ConstGuard { setting_changed: true, nvidia: true, checks: 1 << 40, misses: 3, misses_unexplained: 1, doubles: 70_000,
                    doubles_most: 30, frames: 3600, guard_us: 120_000 }
                TuningSafety { what: 7, last_end: 2, unclean_in_row: 15, nvidia: true, program: 5, choices_kept: 9,
                    choices_dropped: 1, bad_kept: 2, bad_dropped: 3, identity: u64::MAX }
                TuneTranslate { amd: true, failed: true, program: 1, knobs: 0x0100_0045, declared_wave: 2, wave32_form: 12,
                    split_joins: 1, refusal: 4, lds_before: 2304, lds_after: 4096 }
                TuneSiblings { amd: true, nvidia_on: true, programs: 24, made: 60, late: 2, refused: [1, 2, 3, 4, 5, 6, 7, 255] }
                TuneSlot { program: 3, from: 0, to: 2, frame: 12_345, reason: 4 }
                TuningCheckCost { checks: 600, copies: 1800, refused_layout: 1, too_big_root: 2, too_big_table: 3,
                    refused_arena: 4, mib_copied: 300, lost: 5, draw_msaa: 6, draw_depth_write: 7, draw_open_query: 8,
                    draw_twin_state: 9, draw_expanded_rects: 10, draw_args_written: 11, draw_other: 12, draw_checks: 255 }
                TuningDuel { result: 15, variant: 3, aa: true, draw: true, program: 4, a_ns: 120_000, b_ns: 110_000, ratio_x1e4: 9_166, se_x1e5: 120,
                    quads: 64, frames: 900 }
                TuningDuelDrops { variant: 3, draw: true, program: 4, incomplete: 1, spoiled: 2, repeated: 3, overflowed: 4,
                    mixed: 5, queues_seen: 2, mad_x1e5: 77, binds_full: 900 }
                TuningConfirm { result: 3, without_us_x10: 166_000, with_us_x10: 160_000, ratio_x1e4: 9_639, quads: 32,
                    kept: 8, dropped: 1 }
                StreamAtHitch { amd: true, library: true, prefetch: true, title_waited: true, control: true, slow: true,
                    polls_untracked: true, polled_wait_4ms: 63, late_finished: 3, late_started: 1, waiting: 40, running: 8, oldest_waiting_us: 92_000,
                    longest_finished_us: 140_000, unpack_us: 30_000, detile_us: 8_000, warm: 1, store: 20, decoded: 5, memory: 2 }
                LibraryMinute { amd: true, library: true, at_cap: true, not_writing: true, identity_changed: true, pc_layout: true,
                    drive_full: true, state: 3, hits: 5000, misses: 300, entries: 120_000, mib: 9000, pc_hits: 40, pc_saved_ms_x10: 55,
                    hit_permille: 620, hit_permille_last: 480, hit_permille_before: 310, run: 7 }
                AreaLearned { last: true, loaded: true, fresh: true, decayed: true, capped: true, overrun: true, unplaced: true,
                    camera: true, cells: 312, visited: 40, keys: 154_000, keys_most: 3000, file_kib: 2400, placed: 9000,
                    moves: 120, links: 800 }
                PrefetchMinute { level: 2, tier: 3, amd: true, warm_hits: 400, store_not_warm: 100, mib_read: 900, mib_waste: 300 }
                LibraryUpkeep { what: 9, entries: 100, entries_after: 1000, mib: 50, mib_after: 9000, coldest_runs: 0,
                    coldest_uses: 4, ms: 35 }
                PrefetchMore { raced: 10, bad_records: 1, pauses: [1, 2, 3, 4, 4095], set_mib: 700, budget_mib: 1024, ticks: 600 }
                StreamCostMinute { busy_permille: 1000, reads: 9000, late: 40, queue_permille: 600, read_permille: 200,
                    decode_permille: 150, detile_permille: 50, p50_us: 4000, p99_us: 80_000, detile_mib: 300, detile_ms: 900 }
                LibraryDetiledOff { reason: 4, offset: 4096, level: 3, slice: 5, format: 71 }
                LearningReset { what: RESET_LIBRARY | RESET_TUNING, mib: 9000, age_days: 30, by: 3 }
                PrefetchState { tier: 3, why: 5, budget_mib: 2048, runs: [620, 480, 310, 0], run: 7 }
                InflateCache { big: true, nothing_kept: true, hits: 1, misses: 2, ghosts: 3, not_kept: 4, mb_served: 5,
                    mb_held: 6, ms_saved: 7, ms_larger: 8 }
            }
        }

        #[test]
        fn learning_lanes_saturate() {
            // A 70,000 count reads 65,535 in a 16-bit lane, and a code its field's top.
            let x = TuningChoice { compares: 70_000, knob: 200, ..Default::default() };
            let back = TuningChoice::of(&rec(TuningChoice::KIND, x.event()));
            assert_eq!(back.compares, 0xFFFF);
            assert_eq!(back.knob, 15);
            assert_eq!(back.value, 0, "a saturated knob never spills into the value");
            let s = TuneSiblings { refused: [300, 0, 0, 0, 0, 0, 0, 0], ..Default::default() };
            assert_eq!(TuneSiblings::of(&rec(TuneSiblings::KIND, s.event())).refused[..2], [255, 0]);
            let p = PrefetchMore { pauses: [5000, 1, 0, 0, 0], ..Default::default() };
            assert_eq!(PrefetchMore::of(&rec(PrefetchMore::KIND, p.event())).pauses[..2], [4095, 1]);
            let w = StreamAtHitch { polled_wait_4ms: 200, ..Default::default() };
            let (aux, _) = w.event();
            assert_eq!(aux, 63 << 8, "the polled wait stays in bits 8-13");
            let r = TuningReject { offset: NO_OFFSET, ..Default::default() };
            assert_eq!(TuningReject::of(&rec(TuningReject::KIND, r.event())).offset, NO_OFFSET, "u64::MAX means none");
            let c = StreamCostMinute { busy_permille: 999_999, ..Default::default() };
            assert_eq!(StreamCostMinute::of(&rec(StreamCostMinute::KIND, c.event())).busy_permille, 255 * 4);
        }

        #[test]
        fn every_learning_aux_stays_below_the_note_bit() {
            let all_on = |aux: u16| assert_eq!(aux & AUX_NOTE, 0);
            all_on(TuningChoice { knob: 255, value: 255, from_pack: true, loaded: true, frame_checked: true, nvidia: true, ..Default::default() }.event().0);
            all_on(TuningReject { knob: 255, value: 255, reason: 255, in_use: true, nvidia: true, ..Default::default() }.event().0);
            all_on(TuningSafety { what: 255, last_end: 255, unclean_in_row: 255, nvidia: true, ..Default::default() }.event().0);
            all_on(TuningSession { kind: 255, end: true, ended_why: 255, mode: 255, nvidia: true, ..Default::default() }.event().0);
            all_on(StreamAtHitch { polled_wait_4ms: 255, amd: true, slow: true, polls_untracked: true, ..Default::default() }.event().0);
            all_on(LibraryMinute { state: 255, amd: true, pc_layout: true, drive_full: true, ..Default::default() }.event().0);
        }

        /// The draw bit (plan §5b): free in every TUNING layout with each field at its top, set
        /// only by a `draw` field or [`with_draw`], and never the note bit.
        #[test]
        fn every_tuning_aux_leaves_the_draw_bit_free() {
            const { assert!(AUX_DRAW != AUX_NOTE && AUX_DRAW & AUX_NOTE == 0) };
            let free = |name: &str, aux: u16| assert_eq!(aux & (AUX_DRAW | AUX_NOTE), 0, "{name} uses the draw bit");
            free("862", TuningChoice { knob: 255, value: 255, from_pack: true, loaded: true, frame_checked: true, nvidia: true, ..Default::default() }.event().0);
            free("863", TuningReject { knob: 255, value: 255, reason: 255, in_use: true, nvidia: true, ..Default::default() }.event().0);
            free("864", ConstSpecialize { adopted: true, why: 255, nvidia: true, ..Default::default() }.event().0);
            free("865", LdsAutoTrim { amd: true, nvidia: true, all_hot: true, ..Default::default() }.event().0);
            free("866", TuningSession { kind: 255, end: true, ended_why: 255, mode: 255, nvidia: true, ..Default::default() }.event().0);
            free("867", TuningCheck { verdict: 255, unchecked: 255, nvidia: true, indirect: true, ..Default::default() }.event().0);
            free("868", ConstGuard { setting_changed: true, nvidia: true, ..Default::default() }.event().0);
            free("869", TuningSafety { what: 255, last_end: 255, unclean_in_row: 255, nvidia: true, ..Default::default() }.event().0);
            free("875", TuneTranslate { amd: true, failed: true, ..Default::default() }.event().0);
            free("876", TuneSiblings { amd: true, nvidia_on: true, ..Default::default() }.event().0);
            free("877", TuneSlot::default().event().0);
            free("878", TuningCheckCost::default().event().0);
            free("879", TuningDuel { result: 255, variant: 255, aa: true, ..Default::default() }.event().0);
            free("880", TuningDuelDrops { variant: 255, ..Default::default() }.event().0);
            free("881", TuningConfirm { result: 255, ..Default::default() }.event().0);
            // Set by the field or the helper, read back by `is_draw`.
            assert!(is_draw(TuningCheck { draw: true, ..Default::default() }.event().0));
            assert!(is_draw(TuningDuel { draw: true, ..Default::default() }.event().0));
            assert!(is_draw(TuningDuelDrops { draw: true, ..Default::default() }.event().0));
            let aux = with_draw(TuningChoice { knob: knob::OPT_SET, nvidia: true, ..Default::default() }.event().0, true);
            assert!(is_draw(aux) && aux & AUX_NOTE == 0);
            assert_eq!(TuningChoice::of(&rec(TuningChoice::KIND, (aux, [0; 4]))).knob, knob::OPT_SET, "the draw bit leaves the knob");
            assert!(!is_draw(with_draw(0, false)));
            assert_eq!((knob::NAMES[knob::OPT_SET as usize], knob::NAMES[knob::INLINE_FORM as usize]), ("pass set", "inline form"));
            // (The engine's codes: cmac_shader tune `KIND_PASS` 11, `KIND_OPT_SET` 12.)
            assert_eq!((knob::PASS, knob::OPT_SET, knob::NAMES[knob::PASS as usize]), (11, 12, "translator pass"));
            assert_eq!(reject::NAMES[reject::NOT_A_CHECKABLE_DRAW as usize], "not checkable as a draw");
        }

        /// An 878 and an 880 written before the draws' lanes read 0 in them (their counts never
        /// reached the high halves).
        #[test]
        fn older_cost_and_drop_events_read_no_draw_counts() {
            let old878 = EventRec { kind: TuningCheckCost::KIND as u16, p: [pack_u32x2(10, 30), 0, 300, 5], ..Default::default() };
            let c = TuningCheckCost::of(&old878);
            assert_eq!((c.mib_copied, c.lost, c.draw_checks, c.draw_msaa, c.draw_other), (300, 5, 0, 0, 0));
            let old880 = EventRec { kind: TuningDuelDrops::KIND as u16, p: [4, 0, pack_u32x2(5, 2), 77], ..Default::default() };
            let d = TuningDuelDrops::of(&old880);
            assert_eq!((d.mixed, d.queues_seen, d.binds_full, d.draw), (5, 2, 0, false));
        }

        /// The privacy pins (plan §7): these structs carry counts only. Naming every field here
        /// makes adding one (a position, a cell id, a key, a learned value) fail to build until
        /// this test, and its review, are changed too.
        #[test]
        fn area_and_constants_events_carry_counts_only() {
            let AreaLearned {
                last: _,
                loaded: _,
                fresh: _,
                decayed: _,
                capped: _,
                overrun: _,
                unplaced: _,
                camera: _,
                cells: _,
                visited: _,
                keys: _,
                keys_most: _,
                file_kib: _,
                placed: _,
                moves: _,
                links: _,
            } = AreaLearned::default();
            let ConstSpecialize {
                adopted: _,
                why: _,
                nvidia: _,
                program: _,
                fields: _,
                bytes: _,
                instructions_before: _,
                instructions_after: _,
                original_us_x10: _,
                specialized_us_x10: _,
            } = ConstSpecialize::default();
            let ConstGuard {
                setting_changed: _,
                nvidia: _,
                checks: _,
                misses: _,
                misses_unexplained: _,
                doubles: _,
                doubles_most: _,
                frames: _,
                guard_us: _,
            } = ConstGuard::default();
            // The same counts at any place give the same payload: no place enters 899.
            let a = AreaLearned { cells: 10, visited: 10, ..Default::default() };
            assert_eq!(a.event(), AreaLearned { cells: 10, visited: 10, ..Default::default() }.event());
        }
    }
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
