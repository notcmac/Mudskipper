// cmac-key:sibling-begin
// cmac-key:new-work-begin tune
//! Per-program AMD knobs (the learning plan's B1, under `CMAC_TUNE`'s part; 2026-12-23).
//!
//! A knob vector ([`AmdKnobs`]) changes one program's translation and that program's key, and
//! nothing else. It is applied only inside a tuned scope ([`translate_amd_tuned`],
//! [`rules_for_amd_tuned`]) bound to the program's own hash, like Beer RR's `with_rr_raw`:
//!
//! - the stock translation of every program, tuned or not, is never changed: it stays the
//!   original for the exactness check (B3) and the fallback;
//! - a tuned translation is a sibling entry under its own key: [`feed`] puts this part's code
//!   ([`crate::new_work_code`] of [`crate::NewWorkPart::Tune`]) and the program's knob word into
//!   that program's `rules_for` only, so a knob on program X cannot move program Y's key, and
//!   neither turning the part on or off nor editing this file moves any other key, on either
//!   maker (the global keys hold C2's part only, `emit::amd_code_key_for`);
//! - the scope does nothing unless the part is on ([`crate::emit::NEW_WORK_TUNE`], said by
//!   `cmac-gpu`'s `new_work` resolver) **and** the host is AMD's: on an NVIDIA card B is
//!   "replacement folders only" (plan §0b), which `cmac-gpu` makes without the translator.
//!
//! The knobs the plan (v2) keeps, and why none is exact by construction ([`Knob`]):
//!
//! | Knob | Values | Where | Exact? |
//! |---|---|---|---|
//! | `declared_wave` | none / 32 / 64 | `lower.rs`, set after every lowering decision | B3 required |
//! | `split_joins` | inherit / per-lane / widened | `lower.rs` `split_join` | B3 required |
//! | `lds_floor_dwords` | none / 1..=8192 | `lower.rs`, after the compute block's wave decision | B3 required |
//!
//! Dropped: `waves_per_unit` (DXIL carries no occupancy hint; `lds_floor` is its only form)
//! and `lds_meet_all` (it can only add barriers: a correctness field, never a speed knob). Put
//! off: `loop_unroll` (the emitter writes no loop metadata) and `wave32_forms` (only if Phase 0
//! finds a candidate). `replacement` is not the translator's: `cmac-gpu`'s `tune::VariantId`
//! carries it beside this word. Their bits are reserved ([`AmdKnobs::from_word`] refuses them).
//!
//! **The per-program pass word** (wave 3, options-list P1 `opt-mask-scope`; [`PassKnobs`]): inside
//! a tuned scope `emit::shader_opt()` gives that program's own pass word
//! ([`passes_in_scope`]), so every reader of it follows: the module passes (`shader.rs`), the
//! lowering's readers (`lower.rs` `native_ops`, UNIFORM_FIRST, IDIOMS' whole-quad mark,
//! INLINE_TABLE_WORDS, FIRST), and `resource::track`'s SAMPLER_WATERFALL, which runs before the
//! program's hash is entered (so the scope also answers where no hash is entered yet). The word
//! is the process word with the vector's passes turned on, DEAD forced on (GUARDS, DIAMONDS,
//! IDIOMS and NARROW do nothing without it) and the inexact FAST_FP / FAST_MUL_LEGACY /
//! COLOR_MAD taken out (a process word that names one refuses every pass knob). The pass knobs
//! only add passes: AMD's default word (`0x7f`) runs none of them.
//!
//! | Knob | Values | Passes | Exact? |
//! |---|---|---|---|
//! | `wave_uniform` | on | WAVE_UNIFORM (compute only) | B3 required |
//! | `hoist` | all / budget 4 / budget 16 / all with view reads (2026-12-25) | HOIST, the budget and the view reads in `opt.rs` | B3 required |
//! | `place` | one dword / four lanes / first lane | PLACE (+ FOUR_LANE; first lane: + `descriptor_op`'s first-lane arm) | B3 required |
//! | `dom_loads` | on | DOM_LOADS | B3 required |
//! | `raw_width` | join / join + narrow / narrow | WIDE + RAW_READS, NARROW | B3 required |
//! | `sampler_waterfall_drop` | on | SAMPLER_WATERFALL (compute only) | B3 required |
//! | `interval_scan` | on | SCAN (compute only) | B3 required |
//!
//! None is exact by construction: each pass has its own argument, but a set of "exact" passes
//! (0x500E08FF) still changed results on an AMD card, and every mask gives the driver a DXIL shape
//! it never compiled, so every vector needs its own check (attack-2 §0.2).
//!
//! **The pass set** (wave 5, the plan's §5b, design-px §2.1; [`OptSet`]): one program translated
//! with another whole pass word from a short fixed list ([`OPT_SETS`]) in place of the process
//! word, for compute and pixel programs alike (B's first knob that can act on a pixel program).
//! The pass knobs above, if any, then add their passes to the set's word. The list never holds
//! IDIOMS, UNIFORM_FIRST, DIAMONDS or SAMPLER_WATERFALL (DIAMONDS has hung and crashed amdxc), and
//! a set equal to the process word is refused ([`Refusal::SameAsProcess`]): no stock code under
//! another name. On NVIDIA it offers nothing (the scope is AMD's only, and NVIDIA's default word
//! is the wide one already).
//!
//! Safety: the widened split-joins form is refused on RDNA 4 and on AMD cards of no known family
//! (AMD's compiler crashes making it there, `lower.rs` `amd_split_joins_for`), and wherever the
//! host keeps joins per lane by `CMAC_AMD_SPLIT_JOINS=1` (the user's crash switch wins; review
//! waves 0-2 [b1]). On a known older family with no switch the stock form is widened already, so
//! `Widened` changes nothing there today and ends as [`Refusal::NothingApplied`]. A tuned
//! translation is refused before the shader cache's key has read the parts (`build()` first,
//! review B §2.5); a knob that was refused or changed nothing gives an error, never a "sibling"
//! that is the stock program under another name.
//!
//! Black box: each tuned translation made is counted ([`counts`]) and told to the host's note
//! ([`set_note`]): `cmac-gpu` is to record it as event 875 `tune_translate`
//! (`payload::learning::TuneTranslate`; [`TuneNote`] gives its fields) once B's dispatch wiring
//! registers the note (wave 3: at learn/main 71c35599 nothing registers it, and nothing calls
//! [`translate_amd_tuned`] either). Every refusal met is kept ([`TuneOutcome::refusals`]), not
//! only the first.
//!
//! Switch: none of its own. `CMAC_TUNE` (held in `NOT_YET_ON_AMD` and `NOT_YET_ON_NVIDIA` until
//! Gate B) turns the part on; it becomes the AMD default after Gate B (plan §2.2).

use super::{HostShader, ShaderError, by_hash, lower};
use std::cell::Cell;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// The tag of [`feed`]'s part of a program's rules digest ("AMDTUN" 1).
const TUNE_TAG: u64 = 0x414d_4454_554e_0001;

/// The most group memory a compute program may declare, in dwords (32 KiB; `lower.rs`
/// `MAX_CS_LDS_DWORDS`).
pub const MAX_LDS_FLOOR_DWORDS: u16 = 8192;

/// The bits of [`AmdKnobs::word`] that carry no knob of B1: none since 2026-12-25. Bit 2 (kept
/// for `wave32_forms`, put off) is the place knob's atomic merge since 2026-12-25 (the cut plan's
/// PO-K8, [`MERGE_ATOMICS_BIT`]). Bit 5 (was `lds_meet_all`, dropped) and 20-28 carry the pass knobs since wave 3
/// ([`PassKnobs`]), 29-30 the pass set's index since wave 5 ([`OptSet`]); 31 (was kept for
/// design-px §2.2's optional `inline_form`) the hoist knob's view-read form since 2026-12-25
/// (the cut plan's PO-K1 step 3, [`Hoist::AllViews`]), taken only with hoist's bits at 1.
pub const RESERVED_BITS: u32 = 0;

/// 2026-12-25 (the cut plan's PO-K8). The bit of [`AmdKnobs::word`] that adds to the place knob
/// (any of its forms; without one the word is refused) the neighbour merge of a splat's atomics
/// ([`PassKnobs::merge_atomics`], `opt.rs` `merge_neighbour_atomics`).
pub const MERGE_ATOMICS_BIT: u32 = 1 << 2;

/// 2026-12-25 (the cut plan's PO-K1 step 3). The bit of [`AmdKnobs::word`] that makes the hoist
/// knob's [`Hoist::All`] its view-read form [`Hoist::AllViews`] (with hoist's bits 20-21 at 1
/// only: any other hoist value with it is refused).
pub const HOIST_VIEWS_BIT: u32 = 1 << 31;

/// The pass words of the pass set ([`OptSet`]), by its index in [`AmdKnobs::word`] (bits 29-30):
/// 0 none (the process word), 1 `0x500E08FF` (AMD's default `0x7f` with INT_RANGE, GUARDS,
/// BARRIERS, SELECTS, PEEPHOLES, MINMAX and NATIVE_OPS; `perf\lighting-queue.md:128`), 2 its ALU
/// side (`0x7f` with PEEPHOLES, MINMAX, NATIVE_OPS), 3 its guard side (`0x7f` with INT_RANGE,
/// GUARDS, SELECTS). The halves are split so that a compile failure of one side does not hide
/// the other.
pub const OPT_SETS: [u32; 4] = {
    use super::bitcode::opt::{BARRIERS, GUARDS, INT_RANGE, PEEPHOLES, SELECTS};
    let amd = super::AMD_SHADER_OPT;
    let alu = PEEPHOLES | super::MINMAX | super::NATIVE_OPS;
    let guards = INT_RANGE | GUARDS | SELECTS;
    [0, amd | alu | guards | BARRIERS, amd | alu, amd | guards]
};

/// The passes no pass set may hold: IDIOMS, UNIFORM_FIRST, the control-flow reshaper DIAMONDS
/// (it has hung and crashed amdxc, `lighting-queue.md:106`), SAMPLER_WATERFALL, and the inexact
/// float passes.
pub const NEVER_IN_A_SET: u32 = super::bitcode::opt::IDIOMS
    | super::UNIFORM_FIRST
    | super::bitcode::opt::DIAMONDS
    | super::SAMPLER_WATERFALL
    | NOT_EXACT;

// No set may hold one of them (checked when built).
const _: () = assert!((OPT_SETS[1] | OPT_SETS[2] | OPT_SETS[3]) & NEVER_IN_A_SET == 0);

/// The black box's knob kind of the pass set ([`Knob::kind`]). design-px §2.3 named 10, but the
/// payload's `knob` codes give 10 to "several knobs" and [`KIND_PASS`] took 11, so it is 12;
/// `payload::learning::knob::NAMES` gains it with the recorder.
pub const KIND_OPT_SET: u8 = 12;

/// The pass set: one program's whole pass word from [`OPT_SETS`], in place of the process word.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OptSet {
    /// `0x500E08FF`.
    Wide,
    /// Its ALU side.
    AluSide,
    /// Its guard side.
    GuardSide,
}

impl OptSet {
    pub const ALL: [OptSet; 3] = [OptSet::Wide, OptSet::AluSide, OptSet::GuardSide];

    /// Its index in [`OPT_SETS`] (1..=3; the black box's knob value).
    pub const fn index(self) -> u32 {
        match self {
            OptSet::Wide => 1,
            OptSet::AluSide => 2,
            OptSet::GuardSide => 3,
        }
    }

    /// Its pass word.
    pub const fn passes(self) -> u32 {
        OPT_SETS[self.index() as usize]
    }

    const fn of_index(i: u32) -> Option<OptSet> {
        match i {
            1 => Some(OptSet::Wide),
            2 => Some(OptSet::AluSide),
            3 => Some(OptSet::GuardSide),
            _ => None,
        }
    }
}

/// The process pass bits a tuned word never has: not exact (`emit::FAST_FP`,
/// `emit::FAST_MUL_LEGACY`, `emit::COLOR_MAD`).
const NOT_EXACT: u32 = super::FAST_FP | super::FAST_MUL_LEGACY | super::COLOR_MAD;

/// The hoist knob: HOIST, with or without a budget of moved instructions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Hoist {
    /// Every loop-invariant instruction the pass may move.
    All,
    /// At most 4 loop-invariant instructions moved in the program (R6's register budget).
    Budget4,
    /// At most 16.
    Budget16,
    /// 2026-12-25 (the cut plan's PO-K1 step 3, the bilateral grid fd46520032208bed). [`Hoist::All`],
    /// and a texel read of a shader-resource texture (`dx.op.textureLoad`) whose operands are made
    /// outside the loop moves out of it from any block of the loop, where the loop writes no memory
    /// but group memory (`opt.rs` `is_view_texel_read`, `loop_writes_group_memory_only`). Exact:
    /// a view the program reads as a shader resource is never written while it runs (a D3D12
    /// subresource is in a read-only state or unordered access, never both, for one dispatch), the
    /// loop itself writes none, so every pass's read gives the one value the read before the loop
    /// gives; a texel read never faults (out of range or through the null view it gives zeros) and
    /// asks nothing of other lanes, so reading it on a path the loop would not have read it changes
    /// nothing either. Word: hoist's bits at 1 and [`HOIST_VIEWS_BIT`].
    AllViews,
}

impl Hoist {
    /// The most instructions `hoist_loop_invariant` moves in one program (`None`: no limit).
    pub const fn budget(self) -> Option<u32> {
        match self {
            Hoist::All | Hoist::AllViews => None,
            Hoist::Budget4 => Some(4),
            Hoist::Budget16 => Some(16),
        }
    }
}

/// The place-descriptors knob.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Place {
    /// PLACE without FOUR_LANE: one-dword table reads move.
    OneDword,
    /// PLACE and FOUR_LANE: table reads of up to four dwords move too.
    FourLane,
    /// 2026-12-25 (the cut plan's X5). PLACE without FOUR_LANE, and an AMD host's first-lane read
    /// of a draw-invariant heap index is a helper of its handle (`opt.rs` `descriptor_op`): the
    /// index, the read, the clamp and the handle move out of loops and merge as one chain. The
    /// read itself is kept. Value 3 of the place bits (reserved before).
    FirstLane,
}

/// The raw-load-width knob.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RawWidth {
    /// WIDE and RAW_READS, without NARROW.
    Join,
    /// WIDE, RAW_READS and NARROW.
    JoinNarrow,
    /// NARROW without WIDE and RAW_READS.
    Narrow,
}

/// The pass knobs of one program: translator passes turned on for it alone
/// ([`passes_in_scope`]). Every field off = the process word.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct PassKnobs {
    pub wave_uniform: bool,
    pub hoist: Option<Hoist>,
    pub place: Option<Place>,
    pub dom_loads: bool,
    pub raw_width: Option<RawWidth>,
    pub sampler_waterfall_drop: bool,
    pub interval_scan: bool,
    /// 2026-12-25 (the cut plan's PO-K8). With the place knob only ([`MERGE_ATOMICS_BIT`]): a
    /// splat's no-return atomics of one value (max, min, and, or) on a texel and on its right-hand
    /// neighbour, each behind its own branch, merge across neighbouring lanes where their
    /// addresses meet (`opt.rs` `merge_neighbour_atomics` says why that is exact).
    pub merge_atomics: bool,
}

impl PassKnobs {
    /// No pass knob (the default, for constants).
    pub const NONE: PassKnobs = PassKnobs {
        wave_uniform: false,
        hoist: None,
        place: None,
        dom_loads: false,
        raw_width: None,
        sampler_waterfall_drop: false,
        interval_scan: false,
        merge_atomics: false,
    };

    pub fn is_empty(&self) -> bool {
        *self == PassKnobs::default()
    }

    /// Their bits of [`AmdKnobs::word`]: 2 the atomic merge (with place's bits only), 5 interval scan, 20-21 hoist (1 all, 2 budget 4, 3
    /// budget 16; 1 with bit 31 the view-read form), 22-23 place (1 one dword, 2 four lanes, 3 first lane), 24 dom loads, 25-26 raw
    /// width (1 join, 2 join + narrow, 3 narrow), 27 wave uniform, 28 sampler waterfall drop.
    pub fn word(&self) -> u32 {
        let hoist = match self.hoist {
            None => 0,
            Some(Hoist::All) => 1,
            Some(Hoist::Budget4) => 2,
            Some(Hoist::Budget16) => 3,
            Some(Hoist::AllViews) => 1 | HOIST_VIEWS_BIT >> 20,
        };
        let place = match self.place {
            None => 0,
            Some(Place::OneDword) => 1,
            Some(Place::FourLane) => 2,
            Some(Place::FirstLane) => 3,
        };
        let raw = match self.raw_width {
            None => 0,
            Some(RawWidth::Join) => 1,
            Some(RawWidth::JoinNarrow) => 2,
            Some(RawWidth::Narrow) => 3,
        };
        u32::from(self.merge_atomics) << 2
            | u32::from(self.interval_scan) << 5
            | hoist << 20
            | place << 22
            | u32::from(self.dom_loads) << 24
            | raw << 25
            | u32::from(self.wave_uniform) << 27
            | u32::from(self.sampler_waterfall_drop) << 28
    }

    fn from_word(word: u32) -> Result<PassKnobs, Refusal> {
        let hoist = match (word >> 20 & 3, word & HOIST_VIEWS_BIT != 0) {
            (0, false) => None,
            (1, false) => Some(Hoist::All),
            (2, false) => Some(Hoist::Budget4),
            (3, false) => Some(Hoist::Budget16),
            (1, true) => Some(Hoist::AllViews),
            // (the view-read form is hoist's "all" only)
            _ => return Err(Refusal::Reserved),
        };
        let place = match word >> 22 & 3 {
            0 => None,
            1 => Some(Place::OneDword),
            2 => Some(Place::FourLane),
            _ => Some(Place::FirstLane),
        };
        // (2026-12-25, PO-K8: the atomic merge is a form of the place knob)
        let merge_atomics = word & MERGE_ATOMICS_BIT != 0;
        if merge_atomics && place.is_none() {
            return Err(Refusal::Reserved);
        }
        let raw_width = match word >> 25 & 3 {
            0 => None,
            1 => Some(RawWidth::Join),
            2 => Some(RawWidth::JoinNarrow),
            _ => Some(RawWidth::Narrow),
        };
        Ok(PassKnobs {
            wave_uniform: word >> 27 & 1 != 0,
            hoist,
            place,
            dom_loads: word >> 24 & 1 != 0,
            raw_width,
            sampler_waterfall_drop: word >> 28 & 1 != 0,
            interval_scan: word >> 5 & 1 != 0,
            merge_atomics,
        })
    }

    /// The pass word of a program tuned with these knobs where the process word is `base`: the
    /// knobs' passes on, DEAD on, the inexact bits off.
    pub fn apply(&self, base: u32) -> u32 {
        use super::bitcode::opt::{DEAD, DOM_LOADS, FOUR_LANE, HOIST, NARROW, PLACE, RAW_READS, SCAN, WAVE_UNIFORM, WIDE};
        let mut w = base;
        if self.wave_uniform {
            w |= WAVE_UNIFORM;
        }
        if self.hoist.is_some() {
            w |= HOIST;
        }
        match self.place {
            Some(Place::OneDword | Place::FirstLane) => w = (w | PLACE) & !FOUR_LANE,
            Some(Place::FourLane) => w |= PLACE | FOUR_LANE,
            None => {}
        }
        if self.dom_loads {
            w |= DOM_LOADS;
        }
        match self.raw_width {
            Some(RawWidth::Join) => w = (w | WIDE | RAW_READS) & !NARROW,
            Some(RawWidth::JoinNarrow) => w |= WIDE | RAW_READS | NARROW,
            Some(RawWidth::Narrow) => w = (w | NARROW) & !(WIDE | RAW_READS),
            None => {}
        }
        if self.sampler_waterfall_drop {
            w |= super::SAMPLER_WATERFALL;
        }
        if self.interval_scan {
            w |= SCAN;
        }
        (w | DEAD) & !NOT_EXACT
    }

    /// The vector of `knob` alone (an empty one for a knob that is not a pass knob or not set).
    fn only(&self, knob: Knob) -> PassKnobs {
        let mut p = PassKnobs::default();
        match knob {
            Knob::WaveUniform => p.wave_uniform = self.wave_uniform,
            Knob::HoistInvariant => p.hoist = self.hoist,
            Knob::PlaceDescriptors => {
                p.place = self.place;
                p.merge_atomics = self.merge_atomics;
            }
            Knob::DomLoads => p.dom_loads = self.dom_loads,
            Knob::RawLoadWidth => p.raw_width = self.raw_width,
            Knob::SamplerWaterfallDrop => p.sampler_waterfall_drop = self.sampler_waterfall_drop,
            Knob::IntervalScan => p.interval_scan = self.interval_scan,
            Knob::DeclaredWave | Knob::SplitJoins | Knob::LdsFloor | Knob::OptSet => {}
            Knob::HalfForms | Knob::GuardForm | Knob::OverhaulTransforms | Knob::OneExit | Knob::UniformReads => {}
        }
        p
    }

    /// Whether `knob` (set here) changes the pass word `base`, or (the hoist budget) what a pass
    /// does.
    fn changes(&self, knob: Knob, base: u32) -> bool {
        let only = self.only(knob);
        let budget = knob == Knob::HoistInvariant && self.hoist.is_some_and(|h| h.budget().is_some());
        // (2026-12-25: so does hoist's view-read form)
        let budget = budget || (knob == Knob::HoistInvariant && self.hoist == Some(Hoist::AllViews));
        // (the first-lane form changes what PLACE does even where PLACE is on, as a budget does)
        let first_lane = knob == Knob::PlaceDescriptors && self.place == Some(Place::FirstLane);
        // (and so does its atomic merge, 2026-12-25 PO-K8)
        let first_lane = first_lane || (knob == Knob::PlaceDescriptors && self.merge_atomics);
        budget || first_lane || (only.apply(base) ^ base) & knob.pass_bits() != 0
    }
}

/// The wave size a compute program that declares none is given.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DeclaredWave {
    W32,
    W64,
}

impl DeclaredWave {
    pub const fn lanes(self) -> u32 {
        match self {
            DeclaredWave::W32 => 32,
            DeclaredWave::W64 => 64,
        }
    }
}

/// A program's own split-joins choice, in place of the host's (`amd_split_joins_enabled`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SplitJoins {
    /// The joined descriptor stays each lane's own (`NonUniformResourceIndex`).
    PerLane,
    /// The skip is taken wave-wide where the program's shape allows. Refused on RDNA 4 and on
    /// AMD cards of no known family.
    Widened,
}

// ---- the part knobs (2026-12-28, to-do item 11; AMD only, "Tune my PC" only) ----
//
// The translator's per-program AMD parts that a list switch names today (`CMAC_AMD_HALF_ALU`,
// `CMAC_AMD_HALF_VALUE`, `CMAC_AMD_GUARD_SELECTS`, `CMAC_AMD_OVERHAUL`'s transforms,
// `CMAC_AMD_ONE_EXIT`, `CMAC_AMD_SCALAR_READS`, `CMAC_AMD_HELPER_OWN`) offered one program at a time
// as knobs: inside a tuned scope for the program each part's `takes` answers the knob's form
// ([`half_alu_here`] and the rest) in place of its switch's, so the part's own code, key feed and
// note follow; outside one nothing changes. No default list moves and nothing is forced in play:
// a part knob is a "Tune my PC" candidate (`cmac-gpu`'s `tune::part_candidates`), checked by B3
// like every other knob before it may run live.
//
// Word: the knob word had no free bit left (bit 31 is [`HOIST_VIEWS_BIT`]), but the group-memory
// floor's 14 bits (6-19) never hold a value over [`MAX_LDS_FLOOR_DWORDS`] (8192, bit 19 alone).
// A word with bit 19 ([`PART_FLAG_BIT`]) and any of bits 6-18 set was refused before
// ([`Refusal::Reserved`]); it now carries the part knobs in bits 6-18 ([`PartKnobs::bits`]) and no
// floor. Every word an older build wrote keeps its meaning, so `cmac-gpu`'s `KNOBS_VERSION` stays;
// `VariantId` (and its `spare`, which B2's search chains use), the tuning file and event 875 carry
// the word as before. A vector with both a floor and a part knob has no word: it is refused
// ([`Refusal::Reserved`]) before any translation.

/// The knob word's bit that, with any of bits 6-18 set, makes them the part knobs ([`PartKnobs`])
/// in place of a group-memory floor (8192 alone is still the floor's top).
pub const PART_FLAG_BIT: u32 = 1 << 19;

/// The knob word's bits 6-18: the part knobs' (with [`PART_FLAG_BIT`]).
pub const PART_BITS: u32 = 0x1fff << 6;

/// The part knobs' bits of the `keep_rolled` form (to-do 11 K5: an opaque trip bound that keeps a
/// counted loop rolled; `PartKnobs::bits` 9-10): reserved until its offline RGA gate (fd46 or
/// 3811) shows the driver does not fold the bound; [`AmdKnobs::from_word`] refuses them.
pub const PART_KEEP_ROLLED_BITS: u32 = 3 << 9;

/// The black box's knob kind of a part knob ([`Knob::kind`]; `payload::learning::knob::PART`).
pub const KIND_PART: u8 = 14;

/// The half-forms knob (to-do 11 K1): native 16-bit add, subtract and multiply
/// (`CMAC_AMD_HALF_ALU`), the 16-bit value form (`CMAC_AMD_HALF_VALUE`), or both. Never the fused
/// form (`HALF_ALU_FMA`, not exact) nor `dot2`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HalfForm {
    Alu,
    Value,
    Both,
}

impl HalfForm {
    pub const fn alu(self) -> bool {
        matches!(self, HalfForm::Alu | HalfForm::Both)
    }

    pub const fn value(self) -> bool {
        matches!(self, HalfForm::Value | HalfForm::Both)
    }
}

/// The guard-select form knob (to-do 11 K2), in place of `CMAC_AMD_GUARD_SELECTS`' form for the
/// program. `gs` alone is the pass set's guard side ([`OptSet::GuardSide`]) already, so the knob
/// offers the if-regions and the off form.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GuardForm {
    /// None: the program without the part (a default program's own form taken away).
    Off,
    /// Same-guard if-regions alone (`if`).
    If,
    /// The guard side and the if-regions (`gs+if`).
    GsIf,
}

impl GuardForm {
    /// The part's form (`guard_sel`'s form bits; `None`: not taken).
    pub fn form(self) -> Option<u8> {
        use super::bitcode::opt::guard_sel::{FORM_GS, FORM_IF};
        match self {
            GuardForm::Off => None,
            GuardForm::If => Some(FORM_IF),
            GuardForm::GsIf => Some(FORM_GS | FORM_IF),
        }
    }
}

/// The one-exit form knob (to-do 11 K4), in place of `CMAC_AMD_ONE_EXIT`'s form for the program.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ExitForm {
    Exit,
    Loop,
    All,
}

impl ExitForm {
    /// The part's form (`one_exit::FORM_*`).
    pub fn form(self) -> u8 {
        use super::one_exit::{FORM_ALL, FORM_EXIT, FORM_LOOP};
        match self {
            ExitForm::Exit => FORM_EXIT,
            ExitForm::Loop => FORM_LOOP,
            ExitForm::All => FORM_ALL,
        }
    }
}

/// The uniform-reads knob (to-do 11 K6): first-lane scalar reads (`CMAC_AMD_SCALAR_READS`), the
/// helper-lane fold (`CMAC_AMD_HELPER_OWN`), or both.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UniformReads {
    ScalarReads,
    HelperOwn,
    Both,
}

impl UniformReads {
    pub const fn scalar_reads(self) -> bool {
        matches!(self, UniformReads::ScalarReads | UniformReads::Both)
    }

    pub const fn helper_own(self) -> bool {
        matches!(self, UniformReads::HelperOwn | UniformReads::Both)
    }
}

/// The overhaul-transforms knob's bits (to-do 11 K3, [`PartKnobs::overhaul`]): the program's whole
/// `CMAC_AMD_OVERHAUL` transform set, in place of its [`TRANSFORMS`](super::amd_speed::overhaul::TRANSFORMS) row.
pub const OVERHAUL_LOOP_CAPS: u8 = 1;
pub const OVERHAUL_SHARED_BOUNDS: u8 = 2;
pub const OVERHAUL_SCALAR_WRAP: u8 = 4;

/// The transforms' names by bit (`overhaul`'s names, in its key's order).
pub fn overhaul_names(bits: u8) -> Vec<&'static str> {
    use super::amd_speed::overhaul::{LOOP_CAPS, SCALAR_WRAP, SHARED_BOUNDS};
    [(OVERHAUL_SHARED_BOUNDS, SHARED_BOUNDS), (OVERHAUL_LOOP_CAPS, LOOP_CAPS), (OVERHAUL_SCALAR_WRAP, SCALAR_WRAP)]
        .into_iter()
        .filter(|(b, _)| bits & b != 0)
        .map(|(_, n)| n)
        .collect()
}

/// The part knobs of one program (to-do item 11). Every field off = the parts as their switches
/// have them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct PartKnobs {
    pub half: Option<HalfForm>,
    pub guard: Option<GuardForm>,
    /// [`OVERHAUL_LOOP_CAPS`] | [`OVERHAUL_SHARED_BOUNDS`] | [`OVERHAUL_SCALAR_WRAP`] (0: inherit).
    pub overhaul: u8,
    pub one_exit: Option<ExitForm>,
    pub uniform: Option<UniformReads>,
}

impl PartKnobs {
    pub const NONE: PartKnobs = PartKnobs { half: None, guard: None, overhaul: 0, one_exit: None, uniform: None };

    pub fn is_empty(&self) -> bool {
        *self == PartKnobs::NONE
    }

    /// Their 13 bits (the knob word's 6-18 shifted down): 0-1 half (1 alu, 2 value, 3 both), 2-3
    /// guard (1 off, 2 if, 3 gs+if), 4-6 overhaul ([`OVERHAUL_LOOP_CAPS`] and the rest), 7-8 one
    /// exit (1 exit, 2 loop, 3 all), 9-10 keep rolled (reserved, [`PART_KEEP_ROLLED_BITS`]), 11-12
    /// uniform reads (1 scalar reads, 2 helper own, 3 both).
    pub fn bits(&self) -> u32 {
        let half = match self.half {
            None => 0,
            Some(HalfForm::Alu) => 1,
            Some(HalfForm::Value) => 2,
            Some(HalfForm::Both) => 3,
        };
        let guard = match self.guard {
            None => 0,
            Some(GuardForm::Off) => 1,
            Some(GuardForm::If) => 2,
            Some(GuardForm::GsIf) => 3,
        };
        let exit = match self.one_exit {
            None => 0,
            Some(ExitForm::Exit) => 1,
            Some(ExitForm::Loop) => 2,
            Some(ExitForm::All) => 3,
        };
        let uniform = match self.uniform {
            None => 0,
            Some(UniformReads::ScalarReads) => 1,
            Some(UniformReads::HelperOwn) => 2,
            Some(UniformReads::Both) => 3,
        };
        half | guard << 2 | u32::from(self.overhaul & 7) << 4 | exit << 7 | uniform << 11
    }

    /// The part knobs of [`PartKnobs::bits`]; [`Refusal::Reserved`] for the keep-rolled bits.
    pub fn of_bits(bits: u32) -> Result<PartKnobs, Refusal> {
        if bits & PART_KEEP_ROLLED_BITS != 0 || bits >> 13 != 0 {
            return Err(Refusal::Reserved);
        }
        let half = [None, Some(HalfForm::Alu), Some(HalfForm::Value), Some(HalfForm::Both)][(bits & 3) as usize];
        let guard = [None, Some(GuardForm::Off), Some(GuardForm::If), Some(GuardForm::GsIf)][(bits >> 2 & 3) as usize];
        let one_exit = [None, Some(ExitForm::Exit), Some(ExitForm::Loop), Some(ExitForm::All)][(bits >> 7 & 3) as usize];
        let uniform =
            [None, Some(UniformReads::ScalarReads), Some(UniformReads::HelperOwn), Some(UniformReads::Both)][(bits >> 11 & 3) as usize];
        Ok(PartKnobs { half, guard, overhaul: (bits >> 4 & 7) as u8, one_exit, uniform })
    }

    /// The vector of `knob` alone (empty for a knob that is not a part knob or not set).
    fn only(&self, knob: Knob) -> PartKnobs {
        let mut p = PartKnobs::NONE;
        match knob {
            Knob::HalfForms => p.half = self.half,
            Knob::GuardForm => p.guard = self.guard,
            Knob::OverhaulTransforms => p.overhaul = self.overhaul,
            Knob::OneExit => p.one_exit = self.one_exit,
            Knob::UniformReads => p.uniform = self.uniform,
            _ => {}
        }
        p
    }
}

/// One program's knob vector. Every field `None` = the stock translation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct AmdKnobs {
    pub declared_wave: Option<DeclaredWave>,
    pub split_joins: Option<SplitJoins>,
    /// The group memory a compute program declares at least, in dwords (1..=8192).
    pub lds_floor_dwords: Option<u16>,
    /// The program's own translator passes (wave 3).
    pub passes: PassKnobs,
    /// The program's whole pass word from the fixed list, in place of the process word (wave 5).
    pub opt_set: Option<OptSet>,
    /// 2026-12-28 (to-do item 11). The program's own forms of the translator's AMD parts; never
    /// with a floor (they share its bits, [`PART_FLAG_BIT`]).
    pub parts: PartKnobs,
}

impl AmdKnobs {
    /// Whether no knob is set (the stock translation).
    pub fn is_empty(&self) -> bool {
        *self == AmdKnobs::default()
    }

    /// The 32-bit knob word (`cmac-gpu`'s `VariantId::knobs`, the black box's 875 `knobs`):
    /// bits 0-1 the declared wave (0 none, 1 = 32, 2 = 64), 3-4 split joins (0 inherit, 1
    /// per-lane, 2 widened), 6-19 the group-memory floor in dwords (0 none), 2, 5 and 20-28 the
    /// pass knobs ([`PassKnobs::word`]), 29-30 the pass set's index ([`OptSet::index`], 0 none);
    /// [`RESERVED_BITS`] zero.
    pub fn word(&self) -> u32 {
        let wave = match self.declared_wave {
            None => 0,
            Some(DeclaredWave::W32) => 1,
            Some(DeclaredWave::W64) => 2,
        };
        let split = match self.split_joins {
            None => 0,
            Some(SplitJoins::PerLane) => 1,
            Some(SplitJoins::Widened) => 2,
        };
        let floor = u32::from(self.lds_floor_dwords.unwrap_or(0).min(MAX_LDS_FLOOR_DWORDS));
        let set = self.opt_set.map_or(0, OptSet::index);
        // (2026-12-28, to-do 11: the part knobs in the floor's bits, with the flag; a vector with
        // both keeps the floor here and is refused before any translation, `refused_before`)
        let floor = if floor == 0 && !self.parts.is_empty() { PART_FLAG_BIT >> 6 | self.parts.bits() } else { floor };
        wave | split << 3 | floor << 6 | self.passes.word() | set << 29
    }

    /// Whether it changes the pass word (`emit::shader_opt` in its scope): a pass knob or a pass
    /// set.
    pub fn has_pass_word(&self) -> bool {
        !self.passes.is_empty() || self.opt_set.is_some()
    }

    /// The program's pass word where the process word is `base`: the pass set's word in place of
    /// `base` (if set), then the pass knobs' passes on it ([`PassKnobs::apply`]: DEAD on, the
    /// inexact bits off).
    pub fn pass_word(&self, base: u32) -> u32 {
        self.passes.apply(self.opt_set.map_or(base, OptSet::passes))
    }

    /// The vector of a knob word; [`Refusal::Reserved`] for a reserved bit, a value no knob has,
    /// or a floor over [`MAX_LDS_FLOOR_DWORDS`] (a word of a later build, or damaged).
    pub fn from_word(word: u32) -> Result<AmdKnobs, Refusal> {
        // (no reserved bit is left since 2026-12-25, PO-K8: [`RESERVED_BITS`] is 0)
        let declared_wave = match word & 3 {
            0 => None,
            1 => Some(DeclaredWave::W32),
            2 => Some(DeclaredWave::W64),
            _ => return Err(Refusal::Reserved),
        };
        let split_joins = match word >> 3 & 3 {
            0 => None,
            1 => Some(SplitJoins::PerLane),
            2 => Some(SplitJoins::Widened),
            _ => return Err(Refusal::Reserved),
        };
        let floor = word >> 6 & 0x3fff;
        // (2026-12-28, to-do 11: over the floor's top, the part knobs, [`PART_FLAG_BIT`])
        let (floor, parts) = if floor > u32::from(MAX_LDS_FLOOR_DWORDS) {
            (0, PartKnobs::of_bits((word & PART_BITS) >> 6)?)
        } else {
            (floor, PartKnobs::NONE)
        };
        let lds_floor_dwords = (floor != 0).then_some(floor as u16);
        let passes = PassKnobs::from_word(word)?;
        // (index 0 none; 1-3 are every other value bits 29-30 hold)
        let opt_set = OptSet::of_index(word >> 29 & 3);
        Ok(AmdKnobs { declared_wave, split_joins, lds_floor_dwords, passes, opt_set, parts })
    }

    /// The knobs it sets.
    pub fn knobs(&self) -> impl Iterator<Item = Knob> + '_ {
        let p = &self.passes;
        Knob::ALL.into_iter().filter(move |k| match k {
            Knob::DeclaredWave => self.declared_wave.is_some(),
            Knob::SplitJoins => self.split_joins.is_some(),
            Knob::LdsFloor => self.lds_floor_dwords.is_some(),
            Knob::WaveUniform => p.wave_uniform,
            Knob::HoistInvariant => p.hoist.is_some(),
            Knob::PlaceDescriptors => p.place.is_some(),
            Knob::DomLoads => p.dom_loads,
            Knob::RawLoadWidth => p.raw_width.is_some(),
            Knob::SamplerWaterfallDrop => p.sampler_waterfall_drop,
            Knob::IntervalScan => p.interval_scan,
            Knob::OptSet => self.opt_set.is_some(),
            Knob::HalfForms => self.parts.half.is_some(),
            Knob::GuardForm => self.parts.guard.is_some(),
            Knob::OverhaulTransforms => self.parts.overhaul != 0,
            Knob::OneExit => self.parts.one_exit.is_some(),
            Knob::UniformReads => self.parts.uniform.is_some(),
        })
    }
}

/// B1's knobs, with what is known of their exactness (plan §5 B1, review B §2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Knob {
    DeclaredWave,
    SplitJoins,
    LdsFloor,
    WaveUniform,
    HoistInvariant,
    PlaceDescriptors,
    DomLoads,
    RawLoadWidth,
    SamplerWaterfallDrop,
    IntervalScan,
    /// The pass set (wave 5): one of [`OPT_SETS`] in place of the process word.
    OptSet,
    /// 2026-12-28 (to-do 11, the part knobs, [`PartKnobs`]): K1 the half forms.
    HalfForms,
    /// K2 the guard-select form.
    GuardForm,
    /// K3 the overhaul's transforms.
    OverhaulTransforms,
    /// K4 the one-exit form.
    OneExit,
    /// K6 the uniform reads.
    UniformReads,
}

impl Knob {
    pub const ALL: [Knob; 16] = [
        Knob::DeclaredWave,
        Knob::SplitJoins,
        Knob::LdsFloor,
        Knob::WaveUniform,
        Knob::HoistInvariant,
        Knob::PlaceDescriptors,
        Knob::DomLoads,
        Knob::RawLoadWidth,
        Knob::SamplerWaterfallDrop,
        Knob::IntervalScan,
        Knob::OptSet,
        Knob::HalfForms,
        Knob::GuardForm,
        Knob::OverhaulTransforms,
        Knob::OneExit,
        Knob::UniformReads,
    ];

    /// The part knobs ([`PartKnobs`]), in [`TuneOutcome::parts`]' order (2026-12-28).
    pub const PARTS: [Knob; PART_KNOBS] =
        [Knob::HalfForms, Knob::GuardForm, Knob::OverhaulTransforms, Knob::OneExit, Knob::UniformReads];

    /// The pass knobs ([`PassKnobs`]), in [`TuneOutcome::passes`]' order.
    pub const PASSES: [Knob; PASS_KNOBS] = [
        Knob::WaveUniform,
        Knob::HoistInvariant,
        Knob::PlaceDescriptors,
        Knob::DomLoads,
        Knob::RawLoadWidth,
        Knob::SamplerWaterfallDrop,
        Knob::IntervalScan,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Knob::DeclaredWave => "declared wave",
            Knob::SplitJoins => "split joins",
            Knob::LdsFloor => "group memory floor",
            Knob::WaveUniform => "wave-uniform reads",
            Knob::HoistInvariant => "hoist invariant",
            Knob::PlaceDescriptors => "place descriptors",
            Knob::DomLoads => "dominating loads",
            Knob::RawLoadWidth => "raw load width",
            Knob::SamplerWaterfallDrop => "sampler waterfall drop",
            Knob::IntervalScan => "interval scan",
            Knob::OptSet => "pass set",
            Knob::HalfForms => "half forms",
            Knob::GuardForm => "guard-select form",
            Knob::OverhaulTransforms => "overhaul transforms",
            Knob::OneExit => "one-exit form",
            Knob::UniformReads => "uniform reads",
        }
    }

    /// Its place in [`Knob::PASSES`], for a pass knob.
    pub fn pass_index(self) -> Option<usize> {
        Knob::PASSES.iter().position(|k| *k == self)
    }

    /// Its place in [`Knob::PARTS`], for a part knob (2026-12-28).
    pub fn part_index(self) -> Option<usize> {
        Knob::PARTS.iter().position(|k| *k == self)
    }

    /// The process pass bits it sets or clears (0 for the knobs that are not passes, and for the
    /// pass set, which replaces the whole word).
    pub const fn pass_bits(self) -> u32 {
        use super::bitcode::opt::{DOM_LOADS, FOUR_LANE, HOIST, NARROW, PLACE, RAW_READS, SCAN, WAVE_UNIFORM, WIDE};
        match self {
            Knob::DeclaredWave | Knob::SplitJoins | Knob::LdsFloor | Knob::OptSet => 0,
            // (the part knobs change a part's form, not the pass word)
            Knob::HalfForms | Knob::GuardForm | Knob::OverhaulTransforms | Knob::OneExit | Knob::UniformReads => 0,
            Knob::WaveUniform => WAVE_UNIFORM,
            Knob::HoistInvariant => HOIST,
            Knob::PlaceDescriptors => PLACE | FOUR_LANE,
            Knob::DomLoads => DOM_LOADS,
            Knob::RawLoadWidth => WIDE | RAW_READS | NARROW,
            Knob::SamplerWaterfallDrop => super::SAMPLER_WATERFALL,
            Knob::IntervalScan => SCAN,
        }
    }

    /// Whether it is offered to compute programs only: the passes that fold or collapse wave
    /// reads and waterfalls (implicit derivatives in pixel stages; the RDNA 1 pixel hang) and the
    /// interval scan (a compute loop shape).
    pub const fn compute_only(self) -> bool {
        matches!(self, Knob::WaveUniform | Knob::SamplerWaterfallDrop | Knob::IntervalScan)
    }

    /// Whether the knob's translation gives the same bits by construction. None of B1's does:
    /// each needs the exactness check on the card (B3) before it may run live ([`Knob::why`]).
    pub const fn exact_by_construction(self) -> bool {
        false
    }

    /// Whether B3's check must pass before a translation with it runs live: every knob.
    pub const fn needs_check(self) -> bool {
        !self.exact_by_construction()
    }

    /// Why it is not exact by construction.
    pub const fn why(self) -> &'static str {
        match self {
            Knob::DeclaredWave => {
                "an undeclared program may already run at either width, so its translation should be width-agnostic; \
                 that holds only if both widths were exercised (UNVERIFIED), and the translator's first-lane reads are \
                 not in the cross-lane test"
            }
            Knob::SplitJoins => {
                "both forms ship in production and change no float math, but the widened form runs a region wave-wide \
                 that the console ran per lane, resting on `all_lane_blocks`"
            }
            Knob::LdsFloor => {
                "exact only if every group-memory access is in bounds: an access past the declaration is undefined in \
                 DXIL, and padding changes what it reads"
            }
            Knob::WaveUniform => {
                "drops first-lane reads of values the pass proves alike and collapses waterfalls over them; the proof is \
                 the pass's own, AMD's compiler never ran it, and every pass set is a DXIL shape it never compiled"
            }
            Knob::HoistInvariant => {
                "moves only pure work whose operands are made outside the loop (exact by its argument), but the moved \
                 values live across the loop and the set is a DXIL shape AMD's compiler never compiled"
            }
            Knob::PlaceDescriptors => {
                "reads a draw-invariant table word or heap handle once in a common dominator; exact by its argument, \
                 but AMD's compiler has crashed on moved heap indices (B2) and the shape is new to it"
            }
            Knob::DomLoads => {
                "reuses a raw view read in the blocks it dominates while memory is unchanged; it rests on the region \
                 analysis and may lengthen live ranges"
            }
            Knob::RawLoadWidth => {
                "joining or cutting raw loads changes what a read near a view's end gives where the view ends inside a \
                 vector (the check needs such a view); refused for the bounded scalar read programs"
            }
            Knob::SamplerWaterfallDrop => {
                "leaves out a kept sampler's waterfall where its words stay inside the loop; the proof is \
                 `resource::track`'s, and in a pixel stage it would move implicit derivatives (compute only)"
            }
            Knob::IntervalScan => {
                "a wave's joint scan in place of each lane's loop: exact only while no joint load passes a lane's own \
                 bound"
            }
            Knob::OptSet => {
                "every pass of the set is exact by its own argument, but AMD's compiler has never run these sets on \
                 live drivers, and 0x500E08FF has changed results on an AMD card before"
            }
            Knob::HalfForms => {
                "native 16-bit add, subtract and multiply and the 16-bit value form give the same bits for every \
                 non-NaN input (exhaustive 2^32 tests), but a NaN's payload is not proven"
            }
            Knob::GuardForm => {
                "the if-regions keep every operand and only split the block, exact by argument; the shape is new to \
                 AMD's compiler on the programs not in the part's default"
            }
            Knob::OverhaulTransforms => {
                "each transform is exact by its argument (the caps' single exit, one bound a view, the wrap as a \
                 compare), but the sign and the registers differ by program and the driver has refused one before"
            }
            Knob::OneExit => {
                "the mask branches made wave-wide are exact by argument (the loop limit counts rounds only on data \
                 that already hangs the console), but the form has run slower than stock on a program before"
            }
            Knob::UniformReads => {
                "first-lane reads of values the alike analysis proves the same in every lane; the proof is the \
                 analysis's own, and the scalar registers it adds can cost occupancy"
            }
        }
    }

    /// Its kind in the black box's 862/863 (`payload::learning::knob`). The pass knobs share one
    /// new kind, 11 "translator pass" (its value index is [`Knob::pass_index`]); the payload's
    /// `knob::NAMES` gains it with the recorder (wave 4).
    pub const fn kind(self) -> u8 {
        match self {
            Knob::SplitJoins => 1,
            Knob::DeclaredWave => 2,
            // (WAVES_PER_UNIT: "group memory floor / waves a unit")
            Knob::LdsFloor => 5,
            Knob::OptSet => KIND_OPT_SET,
            Knob::HalfForms | Knob::GuardForm | Knob::OverhaulTransforms | Knob::OneExit | Knob::UniformReads => KIND_PART,
            _ => KIND_PASS,
        }
    }
}

/// How many pass knobs there are.
pub const PASS_KNOBS: usize = 7;

/// How many part knobs there are (2026-12-28).
pub const PART_KNOBS: usize = 5;

/// The black box's knob kind of every pass knob ([`Knob::kind`]).
pub const KIND_PASS: u8 = 11;

/// What became of one knob (the black box's `payload::learning::APPLIED` order).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Applied {
    #[default]
    NotAsked,
    Done,
    Refused,
}

impl Applied {
    pub const fn code(self) -> u8 {
        self as u8
    }
}

/// Why a tuned translation was not made, or a knob not applied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The tuning's part is off for this translation (`CMAC_TUNE`).
    PartOff,
    /// Not an AMD host: B's translator knobs are Radeon-shaped.
    NotAmd,
    /// No knob set.
    Empty,
    /// A reserved bit or value in a knob word.
    Reserved,
    /// Asked before the shader cache's key read the parts (`build()` first).
    KeyNotRead,
    /// Not a compute program (the knob is compute-only).
    NotCompute,
    /// The declared wave: the program declares one already (no longer given since 2026-12-24:
    /// [`Refusal::SameAsDeclared`], [`Refusal::WaveDependent`] and [`Refusal::GroupOverWave`]
    /// say why; kept so the codes after it stay).
    AlreadyDeclared,
    /// The declared wave: the group would become one flat row (`Shader::flat_group`).
    FlatRow,
    /// The declared wave: the program's views are coherent (B3 cannot vouch for them).
    CoherentViews,
    /// The widened split joins on RDNA 4 or an AMD card of no known family (compiler crash).
    WidenedOnRdna4,
    /// The group-memory floor: the program has no group memory.
    NoGroupMemory,
    /// The group-memory floor: its declaration is the program's own arrays (`own_barriers`).
    OwnBarriers,
    /// The group-memory floor: full-resolution reflections changed the declaration.
    FullResShrank,
    /// The group-memory floor is not above the declaration.
    NotAbove,
    /// A knob that changed nothing in the program.
    NothingApplied,
    /// The translation failed.
    TranslationFailed,
    /// A pass knob while the process word names an inexact float pass (FAST_FP,
    /// FAST_MUL_LEGACY, COLOR_MAD).
    FastFloat,
    /// The raw load width on a program whose scalar reads keep their bounds
    /// (`by_hash::BOUNDED_SCALAR_READS`).
    BoundedScalarReads,
    /// The widened split joins where `CMAC_AMD_SPLIT_JOINS=1` keeps joins per lane on this host
    /// (the user's crash switch wins; review waves 0-2 [b1]).
    SplitJoinsSwitch,
    /// The pass set's word is the process word already (wave 5): no stock code under another
    /// name.
    SameAsProcess,
    /// The declared wave: the program declares this wave size already (its stock code under
    /// another name).
    SameAsDeclared,
    /// The declared wave: the program declares the other size because its code depends on the
    /// wave (lanes read across, lane masks, a console wave in two host waves, lane pairs, a flat
    /// row): another size would change what it computes.
    WaveDependent,
    /// The declared wave: the program declares the other size and its group does not fit one
    /// wave of 32 lanes, so another size would split the group memory it shares without
    /// barriers across waves.
    GroupOverWave,
    /// 2026-12-28 (to-do 11). The half forms on a card without native 16-bit shader operations
    /// (or not known to have them).
    No16BitOps,
    /// A part knob's form is the one the part's switch gives the program already (its stock code
    /// under another name).
    SameAsDefault,
    /// The overhaul's transforms on a program the driver refused a pipeline for in this process
    /// (`overhaul::fall_back`).
    FellBack,
}

/// How many refusals there are.
pub const REFUSALS: usize = 26;

impl Refusal {
    pub const ALL: [Refusal; REFUSALS] = [
        Refusal::PartOff,
        Refusal::NotAmd,
        Refusal::Empty,
        Refusal::Reserved,
        Refusal::KeyNotRead,
        Refusal::NotCompute,
        Refusal::AlreadyDeclared,
        Refusal::FlatRow,
        Refusal::CoherentViews,
        Refusal::WidenedOnRdna4,
        Refusal::NoGroupMemory,
        Refusal::OwnBarriers,
        Refusal::FullResShrank,
        Refusal::NotAbove,
        Refusal::NothingApplied,
        Refusal::TranslationFailed,
        Refusal::FastFloat,
        Refusal::BoundedScalarReads,
        Refusal::SplitJoinsSwitch,
        Refusal::SameAsProcess,
        Refusal::SameAsDeclared,
        Refusal::WaveDependent,
        Refusal::GroupOverWave,
        Refusal::No16BitOps,
        Refusal::SameAsDefault,
        Refusal::FellBack,
    ];

    /// Its code in event 875's `refusal` lane: 1.. by [`Refusal::ALL`]'s order (0 none).
    pub fn code(self) -> u16 {
        Refusal::ALL.iter().position(|r| *r == self).expect("every refusal is listed") as u16 + 1
    }

    pub const fn words(self) -> &'static str {
        match self {
            Refusal::PartOff => "the tuning is off",
            Refusal::NotAmd => "not an AMD card",
            Refusal::Empty => "no knob",
            Refusal::Reserved => "a reserved knob bit",
            Refusal::KeyNotRead => "before the shader cache's key",
            Refusal::NotCompute => "not a compute program",
            Refusal::AlreadyDeclared => "a wave size declared already",
            Refusal::FlatRow => "the group would become a flat row",
            Refusal::CoherentViews => "coherent views",
            Refusal::WidenedOnRdna4 => "widened split joins on RDNA 4 or an unknown AMD card",
            Refusal::NoGroupMemory => "no group memory",
            Refusal::OwnBarriers => "the program's own group-memory arrays",
            Refusal::FullResShrank => "a full-resolution declaration",
            Refusal::NotAbove => "the floor is not above the declaration",
            Refusal::NothingApplied => "it changed nothing",
            Refusal::TranslationFailed => "the translation failed",
            Refusal::FastFloat => "an inexact float pass in the process word",
            Refusal::BoundedScalarReads => "a program whose scalar reads keep their bounds",
            Refusal::SplitJoinsSwitch => "widened split joins against CMAC_AMD_SPLIT_JOINS=1",
            Refusal::SameAsProcess => "the same as the process pass set",
            Refusal::SameAsDeclared => "the wave size the program declares already",
            Refusal::WaveDependent => "a declared wave size the code depends on",
            Refusal::GroupOverWave => "a declared wave size whose group fills more than one wave of 32",
            Refusal::No16BitOps => "half forms without native 16-bit shader operations",
            Refusal::SameAsDefault => "the form the part's switch gives the program already",
            Refusal::FellBack => "overhaul transforms on a program whose pipeline the driver refused",
        }
    }
}

/// What the translator did with a vector.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TuneOutcome {
    pub declared_wave: Applied,
    pub split_joins: Applied,
    pub lds_floor: Applied,
    /// The compute declaration in dwords before and after the floor (0, 0 when not asked).
    pub lds_before: u32,
    pub lds_after: u32,
    /// The first refusal.
    pub refusal: Option<Refusal>,
    /// Every refusal met, bit `code - 1` ([`Refusal::code`]): a second knob's reason is not lost
    /// behind the first (review waves 0-2 [b1]).
    pub refusals: u32,
    /// What became of each pass knob, by [`Knob::PASSES`]' order.
    pub passes: [Applied; PASS_KNOBS],
    /// What became of the pass set (wave 5).
    pub opt_set: Applied,
    /// What became of each part knob, by [`Knob::PARTS`]' order (2026-12-28).
    pub parts: [Applied; PART_KNOBS],
    /// The process pass word and the program's own ([`PassKnobs::apply`]); both 0 when no pass
    /// knob was asked.
    pub pass_base: u32,
    pub pass_word: u32,
}

impl TuneOutcome {
    fn of(&mut self, knob: Knob) -> &mut Applied {
        match knob {
            Knob::DeclaredWave => &mut self.declared_wave,
            Knob::SplitJoins => &mut self.split_joins,
            Knob::LdsFloor => &mut self.lds_floor,
            Knob::OptSet => &mut self.opt_set,
            k if k.part_index().is_some() => &mut self.parts[k.part_index().expect("a part knob")],
            _ => &mut self.passes[knob.pass_index().expect("a pass knob")],
        }
    }

    /// What became of `knob`.
    pub fn applied(&self, knob: Knob) -> Applied {
        match knob {
            Knob::DeclaredWave => self.declared_wave,
            Knob::SplitJoins => self.split_joins,
            Knob::LdsFloor => self.lds_floor,
            Knob::OptSet => self.opt_set,
            k if k.part_index().is_some() => self.parts[k.part_index().expect("a part knob")],
            _ => self.passes[knob.pass_index().expect("a pass knob")],
        }
    }

    fn refuse(&mut self, why: Refusal) {
        self.refusal.get_or_insert(why);
        self.refusals |= 1 << (why.code() - 1);
    }
}

/// A tuned translation made.
#[derive(Clone, Debug)]
pub struct Tuned {
    pub shader: HostShader,
    pub outcome: TuneOutcome,
}

/// A tuned translation not made: why, what the knobs did, and the translator's error if it
/// failed.
#[derive(Debug)]
pub struct TuneRefused {
    pub refusal: Refusal,
    pub outcome: TuneOutcome,
    pub error: Option<ShaderError>,
}

/// One tuned translation, for the host's note (event 875 `tune_translate`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TuneNote {
    /// The program's hash (`by_hash`'s).
    pub program: u64,
    /// [`AmdKnobs::word`].
    pub knobs: u32,
    pub amd: bool,
    /// Not made (the refusal is in `outcome`).
    pub failed: bool,
    pub outcome: TuneOutcome,
}

impl TuneNote {
    /// Event 875's third word's lanes: the declared wave's [`Applied`], the 32-lane form taken
    /// (0: the knob is put off), split joins' [`Applied`], the [`Refusal::code`] (0 none).
    pub fn lanes(&self) -> [u16; 4] {
        let o = &self.outcome;
        let refusal = o.refusal.map_or(0, Refusal::code);
        [u16::from(o.declared_wave.code()), 0, u16::from(o.split_joins.code()), refusal]
    }

    /// The pass knobs for the black box (wave 3; event 875 takes them with its recorder, wave 4):
    /// bit `i` = pass knob `i` ([`Knob::PASSES`]) done, bit `8 + i` refused; the pass set (wave
    /// 5) in place 7: bit 7 done, bit 15 refused (its index is in the knob word, bits 29-30).
    pub fn pass_lanes(&self) -> u16 {
        const { assert!(PASS_KNOBS < 8) };
        let set = std::iter::once((7, &self.outcome.opt_set));
        self.outcome.passes.iter().enumerate().chain(set).fold(0, |m, (i, a)| match a {
            Applied::Done => m | 1 << i,
            Applied::Refused => m | 1 << (8 + i),
            Applied::NotAsked => m,
        })
    }

    /// 2026-12-28 (to-do 11). The part knobs for the black box: bit `i` = part knob `i`
    /// ([`Knob::PARTS`]) done, bit `8 + i` refused (their forms are in the knob word, bits 6-18
    /// with [`PART_FLAG_BIT`]).
    pub fn part_lanes(&self) -> u16 {
        const { assert!(PART_KNOBS <= 8) };
        self.outcome.parts.iter().enumerate().fold(0, |m, (i, a)| match a {
            Applied::Done => m | 1 << i,
            Applied::Refused => m | 1 << (8 + i),
            Applied::NotAsked => m,
        })
    }
}

/// The counts since the process started.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TuneCounts {
    /// Tuned translations made.
    pub made: u64,
    /// Not made, by [`Refusal::ALL`]'s order.
    pub refused: [u64; REFUSALS],
}

static MADE: AtomicU64 = AtomicU64::new(0);
static REFUSED: [AtomicU64; REFUSALS] = [const { AtomicU64::new(0) }; REFUSALS];
static NOTE: OnceLock<fn(&TuneNote)> = OnceLock::new();

/// The host's note for each tuned translation asked for (once; later calls are ignored).
pub fn set_note(note: fn(&TuneNote)) {
    let _ = NOTE.set(note);
}

/// The counts so far.
pub fn counts() -> TuneCounts {
    TuneCounts { made: MADE.load(Relaxed), refused: std::array::from_fn(|i| REFUSED[i].load(Relaxed)) }
}

fn tell(note: TuneNote) {
    match note.outcome.refusal {
        Some(r) if note.failed => {
            REFUSED[r.code() as usize - 1].fetch_add(1, Relaxed);
        }
        _ => {
            MADE.fetch_add(1, Relaxed);
        }
    }
    #[cfg(test)]
    TEST_NOTES.with(|n| {
        if let Some(all) = n.borrow_mut().as_mut() {
            all.push(note);
        }
    });
    if let Some(f) = NOTE.get() {
        f(&note);
    }
}

thread_local! {
    /// The program the scope is for and its vector.
    static SCOPE: Cell<Option<(u64, AmdKnobs)>> = const { Cell::new(None) };
    /// What the knobs did in this scope's translation.
    static OUTCOME: Cell<TuneOutcome> = const {
        Cell::new(TuneOutcome {
            declared_wave: Applied::NotAsked,
            split_joins: Applied::NotAsked,
            lds_floor: Applied::NotAsked,
            lds_before: 0,
            lds_after: 0,
            refusal: None,
            refusals: 0,
            passes: [Applied::NotAsked; PASS_KNOBS],
            opt_set: Applied::NotAsked,
            parts: [Applied::NotAsked; PART_KNOBS],
            pass_base: 0,
            pass_word: 0,
        })
    };
    /// While the process word is read for a scope's own ([`passes_in_scope`]).
    static IN_BASE: Cell<bool> = const { Cell::new(false) };
    /// What the hoist budget leaves in the module being optimised (`None`: no budget).
    static HOIST_LEFT: Cell<Option<u32>> = const { Cell::new(None) };
    /// 2026-12-25 (PO-K1 step 3). The view reads hoist's view-read form moved in the module being
    /// optimised (each once), and its moves (a read moved out of two nested loops moves twice).
    static VIEW_READS: std::cell::RefCell<(Vec<u32>, u32)> = const { std::cell::RefCell::new((Vec::new(), 0)) };
}

#[cfg(test)]
thread_local! {
    /// A test's host maker (else the translator's `set_host_amd`).
    static TEST_AMD: Cell<Option<bool>> = const { Cell::new(None) };
    /// The notes this thread made while a test collects them.
    static TEST_NOTES: std::cell::RefCell<Option<Vec<TuneNote>>> = const { std::cell::RefCell::new(None) };
}

/// For tests: runs `f` as a host of `amd` with the tuning `on`, on this thread.
#[cfg(test)]
pub(in crate::emit) fn test_host<R>(amd: bool, on: bool, f: impl FnOnce() -> R) -> R {
    let was = TEST_AMD.replace(Some(amd));
    let r = super::with_new_work(if on { super::NEW_WORK_TUNE } else { 0 }, f);
    TEST_AMD.set(was);
    r
}

fn host_amd() -> bool {
    #[cfg(test)]
    if let Some(amd) = TEST_AMD.get() {
        return amd;
    }
    lower::host_is_amd()
}

/// Whether a scope's knobs take effect here: the part on and an AMD host.
fn live() -> bool {
    super::new_work_on(super::NEW_WORK_TUNE) && host_amd()
}

/// The vector in force for `hash` on this thread: inside a scope for that program, with the
/// part on, on an AMD host; else `None`.
fn scoped(hash: u64) -> Option<AmdKnobs> {
    SCOPE.get().filter(|(h, k)| *h == hash && !k.is_empty()).map(|s| s.1).filter(|_| live())
}

/// The vector in force for the program being emitted on this thread (`by_hash::current_hash`).
pub(in crate::emit) fn current() -> Option<AmdKnobs> {
    scoped(by_hash::current_hash())
}

fn note(f: impl FnOnce(&mut TuneOutcome)) {
    OUTCOME.with(|o| {
        let mut v = o.get();
        f(&mut v);
        o.set(v);
    });
}

fn done(knob: Knob) {
    note(|o| {
        let a = o.of(knob);
        if *a != Applied::Refused {
            *a = Applied::Done;
        }
    });
}

fn refused(knob: Knob, why: Refusal) {
    note(|o| {
        *o.of(knob) = Applied::Refused;
        o.refuse(why);
    });
}

/// `program`'s part of its rules digest inside a tuned scope (`by_hash::rules_for`'s sibling
/// feeds): the tag, the knob word and this part's code. Nothing outside one, so every stock
/// key, on every host, is the one it was.
pub(in crate::emit) fn feed(hash: u64, f: &mut by_hash::Feed) -> bool {
    let Some(knobs) = scoped(hash) else {
        return false;
    };
    f.u64(TUNE_TAG);
    f.u32(knobs.word());
    f.bytes(crate::new_work_code(crate::NewWorkPart::Tune));
    true
}

/// Runs `f` with `knobs` as the vector of the program whose hash is `program`.
pub(in crate::emit) fn with_scope<R>(program: u64, knobs: AmdKnobs, f: impl FnOnce() -> R) -> R {
    crate::scope::with_cell(&SCOPE, Some((program, knobs)), f)
}

/// The hash the translator knows a container by, if it parses.
fn program_of(container: &[u8]) -> Result<u64, ShaderError> {
    crate::dxbc::Container::parse(container).map(|c| by_hash::hash(&c))
}

// ---- the knob points (`lower.rs`) ----

/// The declared wave (`lower.rs`, after every lowering decision and after the lowering took the
/// stock `wave_size` it returns, so the forms are tried as for the stock program and only the
/// DXIL's `WaveSize` differs): the wave size the shader is finished with.
///
/// A program the stock lowering gave a wave size (`declared`) may take the other size only where
/// that is exact by its argument (2026-12-24). The lowering declares a size for two reasons:
/// code that depends on the console's wave (`wave_bound`: lanes read across, lane masks as
/// numbers, a console wave in two host waves, lane pairs, a flat row, a whole-wave section
/// emitted as wave reductions or prefixes), which is already emitted
/// for that size, so any other is refused ([`Refusal::WaveDependent`]); and a group of one
/// console wave with group memory, which the console shares within its wave without barriers.
/// The second stays exact at the other size while the whole group fits one wave of either size
/// (at most [`ONE_WAVE_EITHER_SIZE`] threads): every thread is in the one host wave as before,
/// and the group memory, the thread ids and the first lane are the same. A larger group is
/// refused ([`Refusal::GroupOverWave`]), and the size declared already is no sibling
/// ([`Refusal::SameAsDeclared`]). B3's check still proves every such sibling on the card.
pub(in crate::emit) fn declared_wave(
    w: DeclaredWave,
    compute: bool,
    threads: Option<[u32; 3]>,
    declared: Option<u32>,
    wave_bound: bool,
    coherent_views: bool,
) -> Option<u32> {
    let n = w.lanes();
    let why = match threads {
        _ if !compute => Some(Refusal::NotCompute),
        None => Some(Refusal::NotCompute),
        _ if declared == Some(n) => Some(Refusal::SameAsDeclared),
        _ if declared.is_some() && wave_bound => Some(Refusal::WaveDependent),
        Some(t) if declared.is_some() && t.iter().product::<u32>() > ONE_WAVE_EITHER_SIZE => Some(Refusal::GroupOverWave),
        _ if coherent_views => Some(Refusal::CoherentViews),
        // (the negation of `Shader::flat_group`: the group stays the console's)
        Some(t) if t[0] % n != 0 && t.iter().product::<u32>() % n == 0 => Some(Refusal::FlatRow),
        Some(_) => None,
    };
    match why {
        Some(why) => {
            refused(Knob::DeclaredWave, why);
            declared
        }
        None => {
            done(Knob::DeclaredWave);
            Some(n)
        }
    }
}

/// The most threads a group may have for a declared wave size to change to the other one: one
/// wave of the smaller size holds it whole ([`declared_wave`]).
const ONE_WAVE_EITHER_SIZE: u32 = 32;

/// The program's split-joins choice in `Lower::split_join`: whether the skip is taken
/// wave-wide. `shape` is the stock test without the host's term (`amd_split_joins_enabled`),
/// `stock` the stock test.
pub(in crate::emit) fn split_joins(choice: SplitJoins, shape: bool, stock: bool) -> bool {
    let widen = match choice {
        SplitJoins::PerLane => false,
        SplitJoins::Widened => shape,
    };
    if widen != stock {
        done(Knob::SplitJoins);
    }
    widen
}

/// The group-memory floor (`lower.rs`, the compute block, after the wave decision so a
/// program without group memory keeps its declaration): the dwords declared. `uses` says the
/// console code has a group-memory instruction; `own` that the declaration is the program's own
/// arrays (`own_barriers`); `shrunk` that full-resolution reflections changed it.
pub(in crate::emit) fn lds_floor(dwords: u32, floor: u16, uses: bool, own: bool, shrunk: bool) -> u32 {
    let after = u32::from(floor.min(MAX_LDS_FLOOR_DWORDS));
    let why = if dwords == 0 || !uses {
        Some(Refusal::NoGroupMemory)
    } else if own {
        Some(Refusal::OwnBarriers)
    } else if shrunk {
        Some(Refusal::FullResShrank)
    } else if after <= dwords {
        Some(Refusal::NotAbove)
    } else {
        None
    };
    note(|o| (o.lds_before, o.lds_after) = (dwords, if why.is_some() { dwords } else { after }));
    match why {
        Some(why) => {
            refused(Knob::LdsFloor, why);
            dwords
        }
        None => {
            done(Knob::LdsFloor);
            after
        }
    }
}

// ---- the pass word (`emit::shader_opt`, `resource::track`, `bitcode::opt`) ----

/// The pass knobs in force here: a scope's, with the part on, on an AMD host, while its program
/// is the one emitted on this thread or none is entered yet (`resource::track` runs before
/// `emit_forms` enters the hash; a scope translates its one program only).
fn pass_knobs_here() -> Option<PassKnobs> {
    word_knobs_here().map(|k| k.passes)
}

/// The vector in force for the pass word here, as [`pass_knobs_here`]: a scope's whose pass knobs
/// or pass set ([`AmdKnobs::has_pass_word`]) change the word.
fn word_knobs_here() -> Option<AmdKnobs> {
    let (program, knobs) = SCOPE.get()?;
    if !knobs.has_pass_word() || IN_BASE.get() {
        return None;
    }
    let h = by_hash::current_hash();
    (h == 0 || h == program).then_some(knobs).filter(|_| live())
}

/// The process pass word, as `emit::shader_opt` gives it outside any scope.
fn base_passes() -> u32 {
    crate::scope::with_cell(&IN_BASE, true, super::shader_opt)
}

/// 2026-12-25 (the cut plan's X5). Whether `opt.rs` `descriptor_op` takes an AMD host's first-lane
/// read of a heap index as a helper: inside a tuned scope whose place knob is
/// [`Place::FirstLane`], with the part on, on an AMD host ([`pass_knobs_here`]). False everywhere
/// else after one thread-local read, so no stock translation, other program or NVIDIA card sees it.
pub(in crate::emit) fn place_first_lane() -> bool {
    pass_knobs_here().is_some_and(|p| p.place == Some(Place::FirstLane))
}

/// What the first-lane form did to each program's first-lane reads, by program: the last
/// clean-up's counts ([`note_first_lane`]), at most [`MOST_FIRST_LANE_NOTES`] programs.
static FIRST_LANE_NOTES: std::sync::Mutex<Vec<(u64, FirstLaneNote)>> = std::sync::Mutex::new(Vec::new());

/// The most programs [`FIRST_LANE_NOTES`] keeps (`cmac-gpu`'s forced entries are at most 24).
const MOST_FIRST_LANE_NOTES: usize = 64;

/// 2026-12-25 (the cut plan's X5). What `place_descriptors` did with the first-lane form to one
/// program's first-lane reads (`opt.rs`): `placed` moved to a common dominator outside loops (each
/// one read now serving every place it stood), `merged` gone into such a read, `left` where they
/// were (an index that is not draw-invariant, or nothing to move). Every read is kept: `merged`
/// reads are the same read, now once.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FirstLaneNote {
    pub placed: u32,
    pub merged: u32,
    pub left: u32,
}

/// Records `counts` (placed, merged, left) for the program emitted on this thread (`opt.rs`'s
/// `place_descriptors`, only with [`place_first_lane`]): the last clean-up's counts stand.
pub(in crate::emit) fn note_first_lane(counts: [u32; 3]) {
    let program = by_hash::current_hash();
    let note = FirstLaneNote { placed: counts[0], merged: counts[1], left: counts[2] };
    let mut all = FIRST_LANE_NOTES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(slot) = all.iter_mut().find(|(p, _)| *p == program) {
        slot.1 = note;
    } else if all.len() < MOST_FIRST_LANE_NOTES {
        all.push((program, note));
    }
}

/// What the first-lane form did to `program`'s first-lane reads in its last tuned translation, if
/// one was made with it in this process ([`FirstLaneNote`]; `cmac-gpu`'s black box event 980).
pub fn first_lane_note(program: u64) -> Option<FirstLaneNote> {
    let all = FIRST_LANE_NOTES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    all.iter().find(|(p, _)| *p == program).map(|(_, n)| *n)
}

/// `emit::shader_opt`'s answer inside a tuned scope with pass knobs or a pass set: the program's
/// own word ([`AmdKnobs::pass_word`] of the process word). `None` everywhere else, after one
/// thread-local read, so no other program, host or key sees it.
pub(in crate::emit) fn passes_in_scope() -> Option<u32> {
    word_knobs_here().map(|k| k.pass_word(base_passes()))
}

/// `resource::track`'s SAMPLER_WATERFALL (`collapse`, read from the pass word): a scope's
/// sampler-waterfall drop takes effect in a compute program only; elsewhere the process word's
/// bit stands.
pub(crate) fn sampler_waterfall(collapse: bool, compute: bool) -> bool {
    if compute {
        return collapse;
    }
    // (the base is the pass set's word where one is set: no set holds SAMPLER_WATERFALL)
    match word_knobs_here() {
        Some(k) if k.passes.sampler_waterfall_drop => {
            k.opt_set.map_or_else(base_passes, OptSet::passes) & super::SAMPLER_WATERFALL != 0
        }
        _ => collapse,
    }
}

/// At the start of `Module::optimise`: the hoist budget of the program it cleans (none outside
/// a scope with one).
pub(in crate::emit) fn hoist_begin() {
    HOIST_LEFT.set(pass_knobs_here().and_then(|p| p.hoist).and_then(Hoist::budget));
    VIEW_READS.with_borrow_mut(|v| *v = (Vec::new(), 0));
}

/// 2026-12-25 (the cut plan's PO-K1 step 3). Whether `opt.rs` `hoist_loop_invariant` may move a
/// shader-resource texel read out of a loop that writes only group memory: inside a tuned scope
/// whose hoist knob is [`Hoist::AllViews`], with the part on, on an AMD host
/// ([`pass_knobs_here`]). False everywhere else after one thread-local read, so no stock
/// translation, other program or NVIDIA card sees it.
pub(in crate::emit) fn hoist_view_reads() -> bool {
    pass_knobs_here().is_some_and(|p| p.hoist == Some(Hoist::AllViews))
}

/// 2026-12-25 (the cut plan's PO-K8). Whether `opt.rs` `merge_neighbour_atomics` runs: inside a
/// tuned scope whose place knob carries the atomic merge ([`MERGE_ATOMICS_BIT`]), with the part on,
/// on an AMD host ([`pass_knobs_here`]). False everywhere else after one thread-local read, so no
/// stock translation, other program or NVIDIA card sees it.
pub(in crate::emit) fn merge_atomics() -> bool {
    pass_knobs_here().is_some_and(|p| p.merge_atomics && p.place.is_some())
}

/// 2026-12-25 (the cut plan's PO-K8). What the atomic merge did in one program's clean-up
/// (`opt.rs` `merge_neighbour_atomics`): `pairs` pairs of atomic sites (a texel's and its
/// right-hand neighbour's) that now merge across neighbouring lanes, `sites` the atomic sites
/// they cover, `reads` the cross-lane reads made for them. Every atomic site is kept.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AtomicMergeNote {
    pub pairs: u32,
    pub sites: u32,
    pub reads: u32,
}

static ATOMIC_MERGE_NOTES: std::sync::Mutex<Vec<(u64, AtomicMergeNote)>> = std::sync::Mutex::new(Vec::new());

/// Records `note` for the program emitted on this thread (only with [`merge_atomics`]).
pub(in crate::emit) fn note_atomic_merge(note: AtomicMergeNote) {
    let program = by_hash::current_hash();
    let mut all = ATOMIC_MERGE_NOTES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(slot) = all.iter_mut().find(|(p, _)| *p == program) {
        slot.1 = note;
    } else if all.len() < MOST_FIRST_LANE_NOTES {
        all.push((program, note));
    }
}

/// What the atomic merge did in `program`'s last tuned translation that merged a pair, if one was
/// made with it in this process ([`AtomicMergeNote`]; `cmac-gpu`'s black box event 995).
pub fn atomic_merge_note(program: u64) -> Option<AtomicMergeNote> {
    let all = ATOMIC_MERGE_NOTES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    all.iter().find(|(p, _)| *p == program).map(|(_, n)| *n)
}

/// What hoist's view-read form did in each program, by program: the last clean-up's counts that
/// moved one ([`note_view_read`]), at most [`MOST_FIRST_LANE_NOTES`] programs.
static VIEW_READ_NOTES: std::sync::Mutex<Vec<(u64, ViewReadNote)>> = std::sync::Mutex::new(Vec::new());

/// 2026-12-25 (the cut plan's PO-K1 step 3). What hoist's view-read form did in one program's
/// clean-up (`opt.rs` `hoist_loop_invariant`): `reads` texel reads of shader-resource views moved
/// out of loops (each counted once), `moves` their moves (out of each loop of a nest). Every read
/// is kept, once, before the loop; what is made from it moves by hoist's own rules.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ViewReadNote {
    pub reads: u32,
    pub moves: u32,
}

/// In `hoist_loop_invariant`, a view read `inst` moved out of a loop of the program emitted on this
/// thread (only with [`hoist_view_reads`]): counted, and the program's note updated.
pub(in crate::emit) fn note_view_read(inst: u32) {
    let note = VIEW_READS.with_borrow_mut(|(seen, moves)| {
        if !seen.contains(&inst) {
            seen.push(inst);
        }
        *moves += 1;
        ViewReadNote { reads: seen.len() as u32, moves: *moves }
    });
    let program = by_hash::current_hash();
    let mut all = VIEW_READ_NOTES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(slot) = all.iter_mut().find(|(p, _)| *p == program) {
        slot.1 = note;
    } else if all.len() < MOST_FIRST_LANE_NOTES {
        all.push((program, note));
    }
}

/// What hoist's view-read form did in `program`'s last tuned translation that moved a read, if
/// one was made with it in this process ([`ViewReadNote`]; `cmac-gpu`'s black box event 988).
pub fn view_read_note(program: u64) -> Option<ViewReadNote> {
    let all = VIEW_READ_NOTES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    all.iter().find(|(p, _)| *p == program).map(|(_, n)| *n)
}

/// In `hoist_loop_invariant`, before an instruction moves out of its loop: whether the budget
/// has room for it (always, without a budget). An instruction that stays keeps every one made
/// from it in the loop too: the pass moves only what has all its operands outside the loop.
pub(in crate::emit) fn hoist_take() -> bool {
    match HOIST_LEFT.get() {
        None => true,
        Some(0) => false,
        Some(n) => {
            HOIST_LEFT.set(Some(n - 1));
            true
        }
    }
}

/// What becomes of the pass knobs and the pass set of `vector` before any translation, where the
/// process word is `base`, the program's stage is compute (`compute`) and its scalar reads keep
/// their bounds (`bounded`): the outcome with the words and each one's [`Applied`], and the first
/// refusal. The pass set is offered to pixel programs too; the pass knobs are weighed against its
/// word where one is set.
fn pass_outcome(vector: &AmdKnobs, base: u32, compute: bool, bounded: bool) -> TuneOutcome {
    let knobs = &vector.passes;
    let mut o = TuneOutcome { pass_base: base, pass_word: vector.pass_word(base), ..TuneOutcome::default() };
    let fast = base & NOT_EXACT != 0;
    if let Some(set) = vector.opt_set {
        let why = if fast {
            Some(Refusal::FastFloat)
        } else if set.passes() == base {
            Some(Refusal::SameAsProcess)
        } else {
            None
        };
        match why {
            Some(why) => {
                o.opt_set = Applied::Refused;
                o.refuse(why);
            }
            None => o.opt_set = Applied::Done,
        }
    }
    let base = vector.opt_set.map_or(base, OptSet::passes);
    for knob in Knob::PASSES {
        if knobs.only(knob).is_empty() {
            continue;
        }
        let why = if fast {
            Some(Refusal::FastFloat)
        } else if knob.compute_only() && !compute {
            Some(Refusal::NotCompute)
        } else if knob == Knob::RawLoadWidth && bounded {
            Some(Refusal::BoundedScalarReads)
        } else if !knobs.changes(knob, base) {
            Some(Refusal::NothingApplied)
        } else {
            None
        };
        match why {
            Some(why) => {
                *o.of(knob) = Applied::Refused;
                o.refuse(why);
            }
            None => *o.of(knob) = Applied::Done,
        }
    }
    o
}

// ---- the API (`emit::translate_amd_tuned`, `emit::rules_for_amd_tuned`) ----

/// Why a vector cannot be translated at all here, before any translation: `amd` the host,
/// `key_read` whether the shader cache's key has read the parts, `pre_rdna4` whether the host
/// is an AMD card of a known family before RDNA 4, `per_lane_host` whether the host keeps joins
/// per lane (`lower::amd_split_joins_enabled`; on such a family only by `CMAC_AMD_SPLIT_JOINS=1`).
fn refused_before(knobs: &AmdKnobs, on: bool, amd: bool, key_read: bool, pre_rdna4: bool, per_lane_host: bool) -> Option<Refusal> {
    if knobs.is_empty() {
        Some(Refusal::Empty)
    } else if !on {
        Some(Refusal::PartOff)
    } else if !amd {
        Some(Refusal::NotAmd)
    } else if !key_read {
        Some(Refusal::KeyNotRead)
    } else if knobs.split_joins == Some(SplitJoins::Widened) && !pre_rdna4 {
        Some(Refusal::WidenedOnRdna4)
    } else if knobs.split_joins == Some(SplitJoins::Widened) && per_lane_host {
        Some(Refusal::SplitJoinsSwitch)
    } else if knobs.lds_floor_dwords.is_some() && !knobs.parts.is_empty() {
        // (2026-12-28: the part knobs share the floor's bits, [`PART_FLAG_BIT`]: no word holds both)
        Some(Refusal::Reserved)
    } else {
        None
    }
}

/// [`super::translate`] of `container` with `knobs` as its vector: the tuned sibling of the
/// program, or why there is none. An error, never the stock program under another name, where
/// the part is off, the host is not AMD's, the shader cache's key has not read the parts yet,
/// a knob was refused (in any form the translator tried) or one changed nothing. Its key is
/// [`rules_for_amd_tuned`]'s. Told to the note ([`set_note`]) and counted.
pub fn translate_amd_tuned(container: &[u8], knobs: AmdKnobs) -> Result<Tuned, TuneRefused> {
    tuned_with(container, knobs, super::new_work_read())
}

fn tuned_with(container: &[u8], knobs: AmdKnobs, key_read: bool) -> Result<Tuned, TuneRefused> {
    let amd = host_amd();
    let program = program_of(container).unwrap_or(0);
    let pre_rdna4 = lower::host_amd_pre_rdna4();
    let refuse = |refusal: Refusal, outcome: TuneOutcome, error: Option<ShaderError>| -> Result<Tuned, TuneRefused> {
        let outcome = TuneOutcome { refusal: Some(refusal), refusals: outcome.refusals | 1 << (refusal.code() - 1), ..outcome };
        tell(TuneNote { program, knobs: knobs.word(), amd, failed: true, outcome });
        Err(TuneRefused { refusal, outcome, error })
    };
    let per_lane_host = lower::amd_split_joins_enabled();
    if let Some(why) = refused_before(&knobs, super::new_work_on(super::NEW_WORK_TUNE), amd, key_read, pre_rdna4, per_lane_host) {
        return refuse(why, TuneOutcome::default(), None);
    }
    let c = match crate::dxbc::Container::parse(container) {
        Ok(c) => c,
        Err(e) => return refuse(Refusal::TranslationFailed, TuneOutcome::default(), Some(e)),
    };
    // The pass knobs, decided before any translation: the process word, the stage, the program's
    // own rules (wave 3); and the pass set (wave 5).
    let passes = if !knobs.has_pass_word() {
        TuneOutcome::default()
    } else {
        let compute = match super::translated_program(&c) {
            Ok(native) => native.stage == crate::native::HwStage::Cs,
            Err(e) => return refuse(Refusal::TranslationFailed, TuneOutcome::default(), Some(e)),
        };
        let o = pass_outcome(&knobs, super::shader_opt(), compute, by_hash::lowering(&c).bounded_scalar_reads);
        if let Some(why) = o.refusal {
            return refuse(why, o, None);
        }
        o
    };
    // The part knobs (2026-12-28, to-do 11), decided before any translation against what the
    // parts' switches give the program now (outside the scope).
    let mut passes = passes;
    if !knobs.parts.is_empty() {
        part_outcome(&knobs.parts, &PartStock::of(program), native_16bit(), &mut passes);
        if let Some(why) = passes.refusal {
            return refuse(why, passes, None);
        }
    }
    let was = OUTCOME.replace(passes);
    let made = with_scope(program, knobs, || super::translate(container));
    let outcome = OUTCOME.replace(was);
    let shader = match made {
        Ok(shader) => shader,
        Err(e) => return refuse(Refusal::TranslationFailed, outcome, Some(e)),
    };
    // Whether the program changed, the translations say: a pass that found nothing to do, or a
    // split-joins choice marked done in a form the translator then left for the one stock ends
    // in too, gives the stock program (review waves 0-2 [b1]).
    let same = super::translate(container).is_ok_and(|stock| stock.dxil == shader.dxil);
    if let Some(why) = after_translation(&knobs, &outcome, same) {
        return refuse(why, outcome, None);
    }
    tell(TuneNote { program, knobs: knobs.word(), amd, failed: false, outcome });
    Ok(Tuned { shader, outcome })
}

/// Why a tuned translation made is still no sibling: the first refusal met in any form, a knob
/// asked for that no form reached or reached without a change, or (`same`) a translation
/// byte-identical to the stock one.
fn after_translation(knobs: &AmdKnobs, outcome: &TuneOutcome, same: bool) -> Option<Refusal> {
    if let Some(why) = outcome.refusal {
        return Some(why);
    }
    (knobs.knobs().any(|k| outcome.applied(k) != Applied::Done) || same).then_some(Refusal::NothingApplied)
}

/// [`super::rules_for`] of the translation [`translate_amd_tuned`] makes: the program's stock
/// digest with its knob word and this part's code fed in. An error where the vector cannot take
/// effect here (no knob, the part off, not an AMD host, a widened split joins the host refuses,
/// a container that does not parse), never the stock digest under a tuned name (review waves
/// 0-2 [keys]); still, key a tuned entry only by a translation [`translate_amd_tuned`] made.
pub fn rules_for_amd_tuned(container: &[u8], knobs: AmdKnobs) -> Result<[u8; 32], Refusal> {
    let (on, amd) = (super::new_work_on(super::NEW_WORK_TUNE), host_amd());
    let per_lane_host = lower::amd_split_joins_enabled();
    if let Some(why) = refused_before(&knobs, on, amd, true, lower::host_amd_pre_rdna4(), per_lane_host) {
        return Err(why);
    }
    let program = program_of(container).map_err(|_| Refusal::TranslationFailed)?;
    Ok(with_scope(program, knobs, || super::rules_for(container)))
}

/// Whether the program being emitted on this thread has a group-memory floor in force: C2's
/// trim then keeps its declaration whole (`lds_trim.rs`), else it would undo the floor (review
/// waves 0-2 [b1]).
pub(in crate::emit) fn floor_in_scope() -> bool {
    current().is_some_and(|k| k.lds_floor_dwords.is_some())
}

// ---- the part knobs' hooks (2026-12-28, to-do item 11) ----
//
// Each part's `takes` asks here first: inside a tuned scope for `hash` (the tuning's part on, an
// AMD host, [`scoped`]) whose vector sets that part's knob, the knob's form; `None` everywhere
// else after one thread-local read, so the part's switch answers as before, for every other
// program, every stock translation and every NVIDIA card.

/// The part knobs in force for `hash` here (none outside its tuned scope).
fn parts_here(hash: u64) -> Option<PartKnobs> {
    if hash == 0 {
        return None;
    }
    scoped(hash).map(|k| k.parts).filter(|p| !p.is_empty())
}

#[cfg(test)]
thread_local! {
    /// A test's answer for the host's native 16-bit operations (else: present).
    static TEST_NATIVE_16BIT: Cell<Option<Option<bool>>> = const { Cell::new(None) };
}

/// Whether the host runs native 16-bit shader operations (`half_alu::host_native_16bit`; in tests
/// present unless a test says otherwise).
fn native_16bit() -> bool {
    #[cfg(test)]
    {
        TEST_NATIVE_16BIT.get().unwrap_or(Some(true)) == Some(true)
    }
    #[cfg(not(test))]
    {
        super::half_alu::host_native_16bit() == Some(true)
    }
}

/// `half_alu::takes`' answer for `hash` here: `Some(true)` where the half-forms knob asks for the
/// native ALU form on a host with native 16-bit operations; else the switch's.
pub(in crate::emit) fn half_alu_here(hash: u64) -> Option<bool> {
    parts_here(hash).and_then(|p| p.half).filter(|h| h.alu() && native_16bit()).map(|_| true)
}

/// `half_value::takes`' answer for `hash` here, as [`half_alu_here`] for the value form.
pub(in crate::emit) fn half_value_here(hash: u64) -> Option<bool> {
    parts_here(hash).and_then(|p| p.half).filter(|h| h.value() && native_16bit()).map(|_| true)
}

/// `guard_sel::takes`' answer for `hash` here: `Some(form)` (`Some(None)`: not taken) where the
/// guard-select knob is set.
pub(in crate::emit) fn guard_form_here(hash: u64) -> Option<Option<u8>> {
    parts_here(hash).and_then(|p| p.guard).map(GuardForm::form)
}

/// `overhaul`'s transforms for `hash` here: the knob's whole set where the overhaul knob is set
/// (the program is then keyed and transformed as armed with that set alone).
pub(crate) fn overhaul_here(hash: u64) -> Option<Vec<&'static str>> {
    parts_here(hash).map(|p| p.overhaul).filter(|b| *b != 0).map(overhaul_names)
}

/// `one_exit::takes`' answer for `hash` here.
pub(in crate::emit) fn one_exit_here(hash: u64) -> Option<u8> {
    parts_here(hash).and_then(|p| p.one_exit).map(ExitForm::form)
}

/// `scalar_reads::takes`' answer for `hash` here.
pub(in crate::emit) fn scalar_reads_here(hash: u64) -> Option<bool> {
    parts_here(hash).and_then(|p| p.uniform).filter(|u| u.scalar_reads()).map(|_| true)
}

/// `helper_own::takes`' answer for `hash` here.
pub(in crate::emit) fn helper_own_here(hash: u64) -> Option<bool> {
    parts_here(hash).and_then(|p| p.uniform).filter(|u| u.helper_own()).map(|_| true)
}

/// What the parts' switches give `program` today (outside any scope): the stock forms a part
/// knob is weighed against.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct PartStock {
    half_alu: bool,
    half_value: bool,
    guard: Option<u8>,
    /// The overhaul's transforms (empty: not armed), and whether the program fell back.
    overhaul: Vec<&'static str>,
    fell_back: bool,
    one_exit: Option<u8>,
    scalar_reads: bool,
    helper_own: bool,
}

impl PartStock {
    fn of(program: u64) -> PartStock {
        use super::amd_speed::overhaul;
        PartStock {
            half_alu: super::half_alu::takes(program),
            half_value: super::bitcode::opt::half_value::takes(program),
            guard: super::bitcode::opt::guard_sel::takes(program),
            overhaul: if overhaul::armed(program) { overhaul::transforms_now(program) } else { Vec::new() },
            fell_back: overhaul::fell_back(program),
            one_exit: super::one_exit::takes(program),
            scalar_reads: super::scalar_reads::takes(program),
            helper_own: super::bitcode::opt::helper_own::takes(program),
        }
    }
}

/// What becomes of the part knobs of `parts` before any translation, against `stock` (the parts'
/// own answers for the program), on a host with native 16-bit operations or not (`native16`):
/// each one's [`Applied`] in `o`, and its refusals. A form the switch gives the program already is
/// refused ([`Refusal::SameAsDefault`]); a form that finds nothing to do ends as
/// [`Refusal::NothingApplied`] after the translation (its bytes are the stock ones).
fn part_outcome(parts: &PartKnobs, stock: &PartStock, native16: bool, o: &mut TuneOutcome) {
    for knob in Knob::PARTS {
        let only = parts.only(knob);
        if only.is_empty() {
            continue;
        }
        let why = match knob {
            Knob::HalfForms => {
                let h = only.half.expect("set");
                if !native16 {
                    Some(Refusal::No16BitOps)
                } else if (!h.alu() || stock.half_alu) && (!h.value() || stock.half_value) {
                    Some(Refusal::SameAsDefault)
                } else {
                    None
                }
            }
            Knob::GuardForm => (only.guard.expect("set").form() == stock.guard).then_some(Refusal::SameAsDefault),
            Knob::OverhaulTransforms => {
                let mut want = overhaul_names(only.overhaul);
                let mut have = stock.overhaul.clone();
                want.sort_unstable();
                have.sort_unstable();
                if stock.fell_back {
                    Some(Refusal::FellBack)
                } else {
                    (want == have).then_some(Refusal::SameAsDefault)
                }
            }
            Knob::OneExit => (stock.one_exit == Some(only.one_exit.expect("set").form())).then_some(Refusal::SameAsDefault),
            Knob::UniformReads => {
                let u = only.uniform.expect("set");
                ((!u.scalar_reads() || stock.scalar_reads) && (!u.helper_own() || stock.helper_own)).then_some(Refusal::SameAsDefault)
            }
            _ => None,
        };
        match why {
            Some(why) => {
                *o.of(knob) = Applied::Refused;
                o.refuse(why);
            }
            None => *o.of(knob) = Applied::Done,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emit::{NEW_WORK_LDS_TRIM, with_new_work};
    use crate::native::{ComputeIo, HwStage, NativeProgram, ResourceType, RootParam, RootType, StageIo, UsedResource};
    use crate::{io, ir, resource, structure};

    const W32: AmdKnobs =
        AmdKnobs { declared_wave: Some(DeclaredWave::W32), split_joins: None, lds_floor_dwords: None, passes: PassKnobs::NONE, opt_set: None, parts: PartKnobs::NONE };
    const W64: AmdKnobs =
        AmdKnobs { declared_wave: Some(DeclaredWave::W64), split_joins: None, lds_floor_dwords: None, passes: PassKnobs::NONE, opt_set: None, parts: PartKnobs::NONE };
    /// The program hash the tests' scopes are bound to.
    const HASH: u64 = 0x7e57_0000_0000_b001;

    use super::test_host as host;

    #[test]
    fn the_word_round_trips_and_refuses_what_it_does_not_know() {
        let all = [None, Some(DeclaredWave::W32), Some(DeclaredWave::W64)];
        let splits = [None, Some(SplitJoins::PerLane), Some(SplitJoins::Widened)];
        for declared_wave in all {
            for split_joins in splits {
                for lds_floor_dwords in [None, Some(1), Some(640), Some(MAX_LDS_FLOOR_DWORDS)] {
                    for passes in some_passes() {
                        for opt_set in [None, Some(OptSet::Wide), Some(OptSet::GuardSide)] {
                            let k = AmdKnobs { declared_wave, split_joins, lds_floor_dwords, passes, opt_set, parts: PartKnobs::NONE };
                            assert_eq!(AmdKnobs::from_word(k.word()), Ok(k), "{k:?}");
                        }
                    }
                }
            }
        }
        // Every pass knob vector, alone.
        for passes in all_passes() {
            let k = AmdKnobs { passes, ..AmdKnobs::default() };
            assert_eq!(AmdKnobs::from_word(k.word()), Ok(k), "{k:?}");
            assert_eq!(k.word() & !(MERGE_ATOMICS_BIT | 1 << 5 | 0x1ff0_0000 | HOIST_VIEWS_BIT), 0, "{k:?}: the pass bits only");
        }
        assert_eq!(AmdKnobs::default().word(), 0);
        assert!(AmdKnobs::from_word(0).unwrap().is_empty());
        // Bit 2 is the place knob's atomic merge since 2026-12-25 (PO-K8), with place's bits only:
        // alone it is refused. 11bb's AMD default 0x400000 with it is 0x400004.
        assert_eq!(
            AmdKnobs::from_word(0x40_0004).map(|k| (k.passes.place, k.passes.merge_atomics)),
            Ok((Some(Place::OneDword), true))
        );
        // Place's 3 is the first-lane form since 2026-12-25
        // (the cut plan's X5); bit 31 is hoist's view-read form since 2026-12-25 (PO-K1 step 3),
        // with hoist's bits at 1 only: alone or with a budget it is refused.
        assert_eq!(AmdKnobs::from_word(3 << 22).map(|k| k.passes.place), Ok(Some(Place::FirstLane)));
        assert_eq!(AmdKnobs::from_word(1 << 31 | 1 << 20).map(|k| k.passes.hoist), Ok(Some(Hoist::AllViews)));
        assert_eq!(AmdKnobs::from_word(0x8050_0000).map(|k| (k.passes.hoist, k.passes.place)), Ok((Some(Hoist::AllViews), Some(Place::OneDword))));
        // (2026-12-28, to-do 11: a floor over 8192 is the part knobs since; only their keep-rolled bits stay reserved)
        for bad in [MERGE_ATOMICS_BIT, MERGE_ATOMICS_BIT | 1 << 20, 1 << 31, 1 << 31 | 2 << 20, 1 << 31 | 3 << 20, 1 << 31 | 1 << 22, 3, 3 << 3, PART_FLAG_BIT | PART_KEEP_ROLLED_BITS << 6] {
            assert_eq!(AmdKnobs::from_word(bad), Err(Refusal::Reserved), "{bad:#x}");
        }
        // The word stays B1's 32 bits: `cmac-gpu`'s `VariantId` puts the replacement beside it.
        assert_eq!(W32.word(), 1);
        assert_eq!(W64.word(), 2);
    }

    /// Every knob is exact by construction or needs B3: here none is, so every one needs it.
    #[test]
    fn every_knob_needs_the_check_on_the_card() {
        for k in Knob::ALL {
            assert!(k.exact_by_construction() || k.needs_check(), "{k:?}");
            assert!(k.needs_check(), "{k:?}: B1 has no knob exact by construction");
            assert!(!k.why().is_empty());
        }
        assert_eq!(
            Knob::ALL.map(Knob::kind),
            [2, 1, 5, 11, 11, 11, 11, 11, 11, 11, KIND_OPT_SET, KIND_PART, KIND_PART, KIND_PART, KIND_PART, KIND_PART]
        );
        let codes: Vec<u16> = Refusal::ALL.iter().map(|r| r.code()).collect();
        assert_eq!(codes, (1..=REFUSALS as u16).collect::<Vec<u16>>());
        // The wave 2 codes keep their numbers.
        assert_eq!((Refusal::TranslationFailed.code(), Refusal::FastFloat.code()), (16, 17));
        for (i, k) in Knob::PASSES.into_iter().enumerate() {
            assert_eq!(k.pass_index(), Some(i));
            assert_ne!(k.pass_bits(), 0, "{k:?}");
        }
        for k in [Knob::DeclaredWave, Knob::SplitJoins, Knob::LdsFloor] {
            assert_eq!((k.pass_index(), k.pass_bits()), (None, 0));
        }
    }

    // ---- the pass knobs (wave 3) ----

    fn hoists() -> [Option<Hoist>; 5] {
        [None, Some(Hoist::All), Some(Hoist::Budget4), Some(Hoist::Budget16), Some(Hoist::AllViews)]
    }

    fn raws() -> [Option<RawWidth>; 4] {
        [None, Some(RawWidth::Join), Some(RawWidth::JoinNarrow), Some(RawWidth::Narrow)]
    }

    /// Every pass knob vector.
    fn all_passes() -> Vec<PassKnobs> {
        let mut all = Vec::new();
        for wave_uniform in [false, true] {
            for hoist in hoists() {
                for place in [None, Some(Place::OneDword), Some(Place::FourLane), Some(Place::FirstLane)] {
                    for dom_loads in [false, true] {
                        for raw_width in raws() {
                            for sampler_waterfall_drop in [false, true] {
                                for interval_scan in [false, true] {
                                    all.push(PassKnobs {
                                        wave_uniform,
                                        hoist,
                                        place,
                                        dom_loads,
                                        raw_width,
                                        sampler_waterfall_drop,
                                        interval_scan,
                                        merge_atomics: false,
                                    });
                                    // (2026-12-25, PO-K8: place's atomic merge, with place only)
                                    if place.is_some() {
                                        let mut p = *all.last().expect("pushed");
                                        p.merge_atomics = true;
                                        all.push(p);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        all
    }

    /// A few, for the product with the other knobs.
    fn some_passes() -> [PassKnobs; 3] {
        [
            PassKnobs::NONE,
            PassKnobs { dom_loads: true, hoist: Some(Hoist::Budget16), ..PassKnobs::NONE },
            PassKnobs { interval_scan: true, place: Some(Place::FourLane), raw_width: Some(RawWidth::Narrow), ..PassKnobs::NONE },
        ]
    }

    fn pass(knob: Knob) -> PassKnobs {
        let mut p = PassKnobs::NONE;
        match knob {
            Knob::WaveUniform => p.wave_uniform = true,
            Knob::HoistInvariant => p.hoist = Some(Hoist::All),
            Knob::PlaceDescriptors => p.place = Some(Place::OneDword),
            Knob::DomLoads => p.dom_loads = true,
            Knob::RawLoadWidth => p.raw_width = Some(RawWidth::Join),
            Knob::SamplerWaterfallDrop => p.sampler_waterfall_drop = true,
            Knob::IntervalScan => p.interval_scan = true,
            _ => unreachable!(),
        }
        p
    }

    /// The program's word: the knobs' passes on, DEAD forced on, the inexact bits never.
    #[test]
    fn the_pass_word_adds_the_knobs_passes_with_dead_and_never_an_inexact_bit() {
        use crate::emit::bitcode::opt::{DEAD, DOM_LOADS, FOUR_LANE, HOIST, NARROW, PLACE, RAW_READS, SCAN, WAVE_UNIFORM, WIDE};
        let amd = super::super::AMD_SHADER_OPT;
        assert_eq!(PassKnobs::NONE.apply(amd), amd, "no knob: the process word (DEAD is in AMD's)");
        assert_eq!(PassKnobs::NONE.apply(0), DEAD, "DEAD forced on");
        let want = [WAVE_UNIFORM, HOIST, PLACE, DOM_LOADS, WIDE | RAW_READS, super::super::SAMPLER_WATERFALL, SCAN];
        for (k, bits) in Knob::PASSES.into_iter().zip(want) {
            assert_eq!(pass(k).apply(amd), amd | bits, "{k:?}");
            assert!(pass(k).changes(k, amd), "{k:?} changes AMD's default word");
            assert!(!pass(k).changes(k, amd | k.pass_bits() & !(FOUR_LANE | NARROW)), "{k:?} on already");
        }
        // The forms that take a pass off.
        let all = amd | PLACE | FOUR_LANE | WIDE | RAW_READS | NARROW;
        let one = PassKnobs { place: Some(Place::OneDword), ..PassKnobs::NONE };
        assert_eq!(one.apply(all) & (PLACE | FOUR_LANE), PLACE);
        let narrow = PassKnobs { raw_width: Some(RawWidth::Narrow), ..PassKnobs::NONE };
        assert_eq!(narrow.apply(all) & (WIDE | RAW_READS | NARROW), NARROW);
        let both = PassKnobs { raw_width: Some(RawWidth::JoinNarrow), ..PassKnobs::NONE };
        assert_eq!(both.apply(amd) & (WIDE | RAW_READS | NARROW), WIDE | RAW_READS | NARROW);
        // A budget changes what HOIST does even where HOIST is on.
        let budget = PassKnobs { hoist: Some(Hoist::Budget4), ..PassKnobs::NONE };
        assert!(budget.changes(Knob::HoistInvariant, amd | HOIST));
        assert!(!pass(Knob::HoistInvariant).changes(Knob::HoistInvariant, amd | HOIST));
        // Never an inexact bit, whatever the process word.
        for p in all_passes() {
            assert_eq!(p.apply(u32::MAX) & NOT_EXACT, 0, "{p:?}");
            assert_eq!(p.apply(amd) & DEAD, DEAD);
        }
    }

    /// `emit::shader_opt` gives the program's own word inside its scope, and the process word
    /// for any other program, host, or part state, and for a vector with no pass knob.
    #[test]
    fn shader_opt_gives_the_programs_own_word_inside_its_scope_alone() {
        let amd = super::super::AMD_SHADER_OPT;
        let knobs = AmdKnobs { passes: pass(Knob::DomLoads), ..AmdKnobs::default() };
        let word = knobs.passes.apply(amd);
        super::super::with_shader_opt(amd, || {
            for (on_amd, on) in [(true, true), (true, false), (false, true), (false, false)] {
                host(on_amd, on, || {
                    let want = if on_amd && on { word } else { amd };
                    with_scope(HASH, knobs, || {
                        // Before the hash is entered (`resource::track`), and with it.
                        assert_eq!(super::super::shader_opt(), want, "no hash yet: amd {on_amd} on {on}");
                        let _h = by_hash::enter_hash(HASH);
                        assert_eq!(super::super::shader_opt(), want, "amd {on_amd} on {on}");
                        let _other = by_hash::enter_hash(HASH + 1);
                        assert_eq!(super::super::shader_opt(), amd, "another program");
                    });
                    assert_eq!(super::super::shader_opt(), amd, "out of the scope");
                    with_scope(HASH, W32, || assert_eq!(super::super::shader_opt(), amd, "no pass knob"));
                });
            }
        });
        // Every reader the options list names reads `shader_opt`, so each follows the scope; the
        // bits the knobs do not name keep the process word's value.
        let lower = include_str!("../lower.rs");
        for reader in [
            "super::shader_opt() & super::NATIVE_OPS",
            "super::shader_opt() & super::UNIFORM_FIRST",
            "super::shader_opt() & super::bitcode::opt::IDIOMS",
            "super::shader_opt() & super::INLINE_TABLE_WORDS",
            "super::shader_opt() & super::bitcode::opt::FIRST",
        ] {
            assert!(lower.contains(reader), "{reader}");
        }
        let resource = include_str!("../../resource.rs");
        assert!(resource.contains("crate::emit::shader_opt() & crate::emit::SAMPLER_WATERFALL"));
        let kept = super::super::NATIVE_OPS
            | super::super::UNIFORM_FIRST
            | super::super::INLINE_TABLE_WORDS
            | super::super::bitcode::opt::IDIOMS
            | super::super::bitcode::opt::FIRST;
        for p in all_passes() {
            for base in [amd, super::super::bitcode::opt::ALL & !NOT_EXACT, 0] {
                assert_eq!(p.apply(base) & kept, base & kept, "{p:?} {base:#x}");
            }
        }
    }

    #[test]
    fn the_sampler_waterfall_drop_takes_effect_in_compute_alone() {
        let amd = super::super::AMD_SHADER_OPT;
        let knobs = AmdKnobs { passes: pass(Knob::SamplerWaterfallDrop), ..AmdKnobs::default() };
        super::super::with_shader_opt(amd, || {
            host(true, true, || {
                with_scope(HASH, knobs, || {
                    let collapse = super::super::shader_opt() & super::super::SAMPLER_WATERFALL != 0;
                    assert!(collapse, "the scope's word has it");
                    assert!(sampler_waterfall(collapse, true), "compute");
                    assert!(!sampler_waterfall(collapse, false), "a pixel stage keeps the process word's bit");
                });
                // Outside a scope, as read.
                assert!(sampler_waterfall(true, false) && !sampler_waterfall(false, false));
            });
        });
    }

    #[test]
    fn the_hoist_budget_counts_moved_instructions_per_optimise() {
        let take = |n: usize| (0..n).filter(|_| hoist_take()).count();
        host(true, true, || {
            for (hoist, room) in [(Hoist::All, 40), (Hoist::Budget4, 4), (Hoist::Budget16, 16)] {
                let knobs = AmdKnobs { passes: PassKnobs { hoist: Some(hoist), ..PassKnobs::NONE }, ..AmdKnobs::default() };
                with_scope(HASH, knobs, || {
                    let _h = by_hash::enter_hash(HASH);
                    hoist_begin();
                    assert_eq!(take(40), room, "{hoist:?}");
                    // A new module (the next form) starts again.
                    hoist_begin();
                    assert_eq!(take(2), 2);
                });
            }
            // Outside a scope: no budget.
            hoist_begin();
            assert_eq!(take(100), 100);
        });
        // The part off: no budget either.
        let knobs = AmdKnobs { passes: PassKnobs { hoist: Some(Hoist::Budget4), ..PassKnobs::NONE }, ..AmdKnobs::default() };
        host(true, false, || {
            with_scope(HASH, knobs, || {
                hoist_begin();
                assert_eq!(take(10), 10);
            })
        });
        HOIST_LEFT.set(None);
    }

    #[test]
    fn pass_knobs_are_refused_where_they_cannot_be_exact_or_change_nothing() {
        use crate::emit::bitcode::opt::DOM_LOADS;
        let amd = super::super::AMD_SHADER_OPT;
        let at = |p: PassKnobs, base, compute, bounded| pass_outcome(&AmdKnobs { passes: p, ..AmdKnobs::default() }, base, compute, bounded);
        // Each knob on AMD's default word, in compute: done.
        for k in Knob::PASSES {
            let o = at(pass(k), amd, true, false);
            assert_eq!((o.applied(k), o.refusal), (Applied::Done, None), "{k:?}");
            assert_eq!((o.pass_base, o.pass_word), (amd, pass(k).apply(amd)));
        }
        // An inexact float pass in the process word refuses them all.
        for fast in [super::super::FAST_FP, super::super::FAST_MUL_LEGACY, super::super::COLOR_MAD] {
            assert_eq!(at(pass(Knob::DomLoads), amd | fast, true, false).refusal, Some(Refusal::FastFloat));
        }
        // Compute only.
        for k in Knob::PASSES {
            let o = at(pass(k), amd, false, false);
            if k.compute_only() {
                assert_eq!((o.applied(k), o.refusal), (Applied::Refused, Some(Refusal::NotCompute)), "{k:?}");
            } else {
                assert_eq!(o.refusal, None, "{k:?}");
            }
        }
        assert_eq!(at(pass(Knob::RawLoadWidth), amd, true, true).refusal, Some(Refusal::BoundedScalarReads));
        assert_eq!(at(pass(Knob::DomLoads), amd, true, true).refusal, None, "only the raw width");
        assert_eq!(at(pass(Knob::DomLoads), amd | DOM_LOADS, true, false).refusal, Some(Refusal::NothingApplied));
        // The black box's lanes: done and refused by the knob's place.
        let mut o = at(PassKnobs { dom_loads: true, wave_uniform: true, ..PassKnobs::NONE }, amd, false, false);
        o.passes[Knob::DomLoads.pass_index().unwrap()] = Applied::Done;
        let note = TuneNote { program: HASH, knobs: 0, amd: true, failed: true, outcome: o };
        assert_eq!(note.pass_lanes(), 1 << 3 | 1 << 8);
    }

    /// Each pass knob, through the lowering of the synthetic programs: the translation is made
    /// and passes the validator, and with no knob it is the stock one.
    #[test]
    fn every_pass_knob_translates_and_validates() {
        super::super::with_shader_opt(super::super::AMD_SHADER_OPT, every_pass_knob_on_amds_word);
    }

    fn every_pass_knob_on_amds_word() {
        for lds in [false, true] {
            let s = sample(lds);
            let (stock, _, _) = lowered(&s, None);
            let (none, _, _) = lowered(&s, Some(AmdKnobs::default()));
            assert_eq!(none.dxil, stock.dxil, "an empty vector");
            for p in all_passes().into_iter().step_by(37).chain(Knob::PASSES.map(pass)) {
                let (tuned, _, _) = lowered(&s, Some(AmdKnobs { passes: p, ..AmdKnobs::default() }));
                validate(&tuned.dxil);
            }
        }
    }

    /// The scope is the program's alone, and only with the part on and an AMD host.
    #[test]
    fn the_scope_is_one_programs_and_only_with_the_part_on_an_amd_card() {
        for (amd, on) in [(true, true), (true, false), (false, true), (false, false)] {
            host(amd, on, || {
                let _h = by_hash::enter_hash(HASH);
                assert_eq!(current(), None, "no scope");
                with_scope(HASH, W32, || {
                    assert_eq!(current(), (amd && on).then_some(W32), "amd {amd} on {on}");
                    let _other = by_hash::enter_hash(HASH + 1);
                    assert_eq!(current(), None, "another program");
                });
                with_scope(HASH, AmdKnobs::default(), || assert_eq!(current(), None, "an empty vector"));
            });
        }
        // Another part does not turn it on.
        let was = TEST_AMD.replace(Some(true));
        with_new_work(NEW_WORK_LDS_TRIM, || with_scope(HASH, W32, || assert_eq!(scoped(HASH), None)));
        TEST_AMD.set(was);
    }

    #[test]
    fn a_vector_that_cannot_take_effect_is_refused_before_any_translation() {
        let widened = AmdKnobs { split_joins: Some(SplitJoins::Widened), ..AmdKnobs::default() };
        let per_lane = AmdKnobs { split_joins: Some(SplitJoins::PerLane), ..AmdKnobs::default() };
        assert_eq!(refused_before(&AmdKnobs::default(), true, true, true, true, false), Some(Refusal::Empty));
        assert_eq!(refused_before(&W32, false, true, true, true, false), Some(Refusal::PartOff));
        assert_eq!(refused_before(&W32, true, false, true, true, false), Some(Refusal::NotAmd));
        assert_eq!(refused_before(&W32, true, true, false, true, false), Some(Refusal::KeyNotRead));
        assert_eq!(refused_before(&W32, true, true, true, false, false), None);
        // The compiler crash: never widened on RDNA 4 or an AMD card of no known family.
        assert_eq!(refused_before(&widened, true, true, true, false, false), Some(Refusal::WidenedOnRdna4));
        assert_eq!(refused_before(&widened, true, true, true, true, false), None);
        assert_eq!(refused_before(&per_lane, true, true, true, false, false), None);
        // The user's switch (`CMAC_AMD_SPLIT_JOINS=1`) keeps joins per lane on an older family:
        // the widened form is refused there too; per-lane stays allowed (review waves 0-2 [b1]).
        assert_eq!(refused_before(&widened, true, true, true, true, true), Some(Refusal::SplitJoinsSwitch));
        assert_eq!(refused_before(&per_lane, true, true, true, true, true), None);
        // Through the API: told and counted, and nothing translated.
        TEST_NOTES.with(|n| *n.borrow_mut() = Some(Vec::new()));
        let before = counts();
        let r = host(false, true, || tuned_with(&[], W32, true)).unwrap_err();
        assert_eq!((r.refusal, r.error.is_none()), (Refusal::NotAmd, true));
        let r = host(true, true, || tuned_with(&[], W32, false)).unwrap_err();
        assert_eq!(r.refusal, Refusal::KeyNotRead);
        let r = host(true, true, || tuned_with(&[], W32, true)).unwrap_err();
        assert_eq!((r.refusal, r.error.is_some()), (Refusal::TranslationFailed, true));
        let notes = TEST_NOTES.with(|n| n.borrow_mut().take()).unwrap();
        assert_eq!(notes.len(), 3);
        assert!(notes.iter().all(|n| n.failed && n.knobs == 1));
        assert_eq!(notes[0].lanes(), [0, 0, 0, Refusal::NotAmd.code()]);
        let after = counts();
        assert!(after.refused[Refusal::NotAmd.code() as usize - 1] > before.refused[Refusal::NotAmd.code() as usize - 1]);
    }

    #[test]
    fn the_declared_wave_keeps_the_group_the_consoles() {
        let at = |w, compute, threads, declared, coherent| {
            OUTCOME.set(TuneOutcome::default());
            let wave = declared_wave(w, compute, threads, declared, false, coherent);
            (wave, OUTCOME.get())
        };
        let (wave, o) = at(DeclaredWave::W32, true, Some([64, 1, 1]), None, false);
        assert_eq!((wave, o.declared_wave, o.refusal), (Some(32), Applied::Done, None));
        let (wave, o) = at(DeclaredWave::W64, true, Some([8, 8, 1]), None, false);
        assert_eq!((wave, o.declared_wave, o.refusal), (None, Applied::Refused, Some(Refusal::FlatRow)));
        // 8x4: 32 threads, a flat row in waves of 32; 8x2 in waves of 32 is not whole waves.
        assert_eq!(at(DeclaredWave::W32, true, Some([8, 4, 1]), None, false).1.refusal, Some(Refusal::FlatRow));
        assert_eq!(at(DeclaredWave::W32, true, Some([8, 2, 1]), None, false).0, Some(32));
        // A group of 64 declared for its group memory does not fit one wave of 32.
        assert_eq!(at(DeclaredWave::W32, true, Some([64, 1, 1]), Some(64), false), (Some(64), TuneOutcome {
            declared_wave: Applied::Refused,
            refusal: Some(Refusal::GroupOverWave),
            refusals: 1 << (Refusal::GroupOverWave.code() - 1),
            ..TuneOutcome::default()
        }));
        assert_eq!(at(DeclaredWave::W32, true, Some([64, 1, 1]), None, true).1.refusal, Some(Refusal::CoherentViews));
        assert_eq!(at(DeclaredWave::W32, false, None, None, false).1.refusal, Some(Refusal::NotCompute));
        assert_eq!(at(DeclaredWave::W32, false, Some([64, 1, 1]), None, false).1.refusal, Some(Refusal::NotCompute));
    }

    /// A declared wave size takes the other size only where the code does not depend on it and
    /// the group fits one wave of either size (2026-12-24).
    #[test]
    fn a_declared_wave_takes_the_other_size_only_where_that_is_exact() {
        let at = |w, threads, declared, bound| {
            OUTCOME.set(TuneOutcome::default());
            let wave = declared_wave(w, true, Some(threads), declared, bound, false);
            (wave, OUTCOME.get().declared_wave, OUTCOME.get().refusal)
        };
        // The size declared already: its stock code under another name.
        assert_eq!(at(DeclaredWave::W64, [64, 1, 1], Some(64), false), (Some(64), Applied::Refused, Some(Refusal::SameAsDeclared)));
        assert_eq!(at(DeclaredWave::W32, [32, 1, 1], Some(32), true), (Some(32), Applied::Refused, Some(Refusal::SameAsDeclared)));
        // Code tied to its size keeps it, whatever the group.
        assert_eq!(at(DeclaredWave::W32, [32, 1, 1], Some(64), true), (Some(64), Applied::Refused, Some(Refusal::WaveDependent)));
        assert_eq!(at(DeclaredWave::W64, [16, 1, 1], Some(32), true), (Some(32), Applied::Refused, Some(Refusal::WaveDependent)));
        // A group of one wave with group memory: the other size while the group fits 32 lanes.
        assert_eq!(at(DeclaredWave::W32, [32, 1, 1], Some(64), false), (Some(32), Applied::Done, None));
        assert_eq!(at(DeclaredWave::W64, [16, 2, 1], Some(32), false), (Some(64), Applied::Done, None));
        assert_eq!(at(DeclaredWave::W32, [48, 1, 1], Some(64), false), (Some(64), Applied::Refused, Some(Refusal::GroupOverWave)));
        // (8x4 in waves of 32 would be a flat row: still refused.)
        assert_eq!(at(DeclaredWave::W32, [8, 4, 1], Some(64), false), (Some(64), Applied::Refused, Some(Refusal::FlatRow)));
        // An undeclared program ignores `wave_bound` (its translation is width-agnostic).
        assert_eq!(at(DeclaredWave::W32, [64, 1, 1], None, true), (Some(32), Applied::Done, None));
        for r in [Refusal::SameAsDeclared, Refusal::WaveDependent, Refusal::GroupOverWave] {
            assert!(!r.words().is_empty() && r.code() as usize <= REFUSALS);
        }
    }

    #[test]
    fn split_joins_are_done_only_where_they_change_the_choice() {
        for (choice, shape, stock, widen, changed) in [
            (SplitJoins::PerLane, true, true, false, true),
            (SplitJoins::PerLane, true, false, false, false),
            (SplitJoins::Widened, true, false, true, true),
            (SplitJoins::Widened, false, false, false, false),
            (SplitJoins::Widened, true, true, true, false),
        ] {
            OUTCOME.set(TuneOutcome::default());
            assert_eq!(split_joins(choice, shape, stock), widen, "{choice:?} {shape} {stock}");
            let want = if changed { Applied::Done } else { Applied::NotAsked };
            assert_eq!(OUTCOME.get().split_joins, want, "{choice:?} {shape} {stock}");
        }
    }

    /// `lds_floor` is refused where `own_barriers` is set, and wherever it is not plainly a pad.
    #[test]
    fn the_floor_only_pads_a_plain_declaration() {
        let at = |dwords, floor, uses, own, shrunk| {
            OUTCOME.set(TuneOutcome::default());
            let after = lds_floor(dwords, floor, uses, own, shrunk);
            let o = OUTCOME.get();
            (after, o.lds_floor, o.refusal, (o.lds_before, o.lds_after))
        };
        assert_eq!(at(128, 1024, true, false, false), (1024, Applied::Done, None, (128, 1024)));
        assert_eq!(at(128, 1024, true, true, false), (128, Applied::Refused, Some(Refusal::OwnBarriers), (128, 128)));
        assert_eq!(at(128, 1024, true, false, true).2, Some(Refusal::FullResShrank));
        assert_eq!(at(0, 1024, true, false, false).2, Some(Refusal::NoGroupMemory));
        assert_eq!(at(128, 1024, false, false, false).2, Some(Refusal::NoGroupMemory));
        assert_eq!(at(1024, 1024, true, false, false).2, Some(Refusal::NotAbove));
        assert_eq!(at(128, u16::MAX, true, false, false).0, u32::from(MAX_LDS_FLOOR_DWORDS));
        // A refusal sticks over a later form's success.
        OUTCOME.set(TuneOutcome::default());
        lds_floor(128, 1024, true, true, false);
        lds_floor(128, 1024, true, false, false);
        assert_eq!((OUTCOME.get().lds_floor, OUTCOME.get().refusal), (Applied::Refused, Some(Refusal::OwnBarriers)));
    }

    // ---- through the lowering: a synthetic program (the builder of `wave32_retry`'s tests) ----

    struct Sample {
        native: NativeProgram,
        p: ir::Program,
        st: structure::Structured,
        res: resource::Resources,
        io: io::Io,
    }

    /// A console wave64 compute program of 64 threads that reads no other lane: it stores its
    /// first vector register (with `lds`, after a group-memory round trip: `ds_write_b32` then
    /// `ds_read_b32` at its own address, one 512-byte granule declared) to a UAV.
    fn sample(lds: bool) -> Sample {
        sample_of(lds, 64)
    }

    /// [`sample`] with a group of `threads` in one row.
    fn sample_of(lds: bool, threads: u32) -> Sample {
        const S_ENDPGM: u32 = 0xBF81_0000;
        let mut words = vec![
            // s_mov_b32 s5, 0
            0xBE80_0000 | 5 << 16 | 0x03 << 8 | 0x80,
            // s_load_dwordx4 s[8:11], s[4:5], 0
            0x3D << 26 | 0x02 << 18 | 8 << 6 | (4 >> 1),
            125 << 25,
        ];
        let mut stored = 0u32;
        if lds {
            // ds_write_b32 v0, v0; ds_read_b32 v1, v0
            words.extend([0x36 << 26 | 0x0d << 18, 0]);
            words.extend([0x36 << 26 | 0x36 << 18, 1 << 24]);
            stored = 1;
        }
        // buffer_store_dword v<stored>, off, s[8:11], 0
        words.extend([0x38 << 26 | 0x1C << 18, 0x80 << 24 | (8 >> 2) << 16 | stored << 8]);
        words.push(S_ENDPGM);
        let rsrc2 = 5 << 1 | u32::from(lds) << 15;
        let native = NativeProgram {
            stage: HwStage::Cs,
            wave64: true,
            vgprs: 8,
            layout: vec![
                RootParam { root: RootType::Constants, table_offset_dwords: 0, sgprs: 4, base_register: 0, user_data: 0, slot: 0 },
                RootParam { root: RootType::Table, table_offset_dwords: 0, sgprs: 1, base_register: 0, user_data: 4, slot: 1 },
            ],
            used: vec![UsedResource {
                kind: ResourceType::Uav,
                root: RootType::Table,
                table_offset_dwords: 0,
                lower_bound: 0,
                stride: 0,
                dwords: 4,
                user_data: 4,
                slot: 1,
            }],
            io: StageIo::Cs(ComputeIo { rsrc2, threads: [threads, 1, 1] }),
            code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
        };
        let p = ir::build(&native.code, native.wave64, native.vgprs).expect("ir::build");
        let st = structure::structure(&p).expect("structure");
        let res = resource::track(&p, &native.layout, native.stage, Some(&st)).expect("resource::track");
        let io = io::raise(&p, &native).expect("io::raise");
        Sample { native, p, st, res, io }
    }

    fn empty_container() -> crate::dxbc::Container<'static> {
        crate::dxbc::Container { digest: [0; 16], version: (0, 0), size: 0, parts: Vec::new(), raw: &[] }
    }

    /// The sample lowered as program [`HASH`] on a 64-lane AMD host with the part on, with
    /// `knobs` in scope (or none): the translation, the wave size the lowering returned, what
    /// the knobs did.
    fn lowered(s: &Sample, knobs: Option<AmdKnobs>) -> (HostShader, Option<u32>, TuneOutcome) {
        host(true, true, || {
            crate::scope::with_cell(&lower::TEST_HOST_WAVE32, Some(false), || {
                let _h = by_hash::enter_hash(HASH);
                let was = OUTCOME.replace(TuneOutcome::default());
                let emit = || super::super::emit_program(&empty_container(), &s.native, &s.p, &s.st, &s.io, &s.res);
                let (shader, wave) = match knobs {
                    Some(k) => with_scope(HASH, k, emit),
                    None => emit(),
                }
                .expect("translates");
                (shader, wave, OUTCOME.replace(was))
            })
        })
    }

    fn validate(bytes: &[u8]) {
        let default = crate::emit::validator::Validator::default_path();
        match crate::emit::validator::Validator::load(default.as_deref()) {
            Ok(mut v) => v.validate(&mut bytes.to_vec()).expect("DXIL validation failed"),
            Err(err) => assert!(!(cfg!(windows) && default.is_some()), "dxil.dll at {default:?} did not load: {err}"),
        }
    }

    /// A program that declares no wave gets the one asked for in its DXIL alone: the lowering
    /// returns the stock wave size (so the forms are tried as for the stock program), and each
    /// translation passes the validator.
    #[test]
    fn the_declared_wave_changes_the_dxil_alone() {
        let s = sample(false);
        let (stock, stock_wave, o) = lowered(&s, None);
        assert_eq!((stock_wave, o), (None, TuneOutcome::default()), "an undeclared program");
        for knobs in [W32, W64] {
            let (tuned, wave, o) = lowered(&s, Some(knobs));
            assert_eq!(wave, stock_wave, "{knobs:?}: the forms see the stock wave");
            assert_eq!((o.declared_wave, o.refusal), (Applied::Done, None), "{knobs:?}");
            assert_ne!(tuned.dxil, stock.dxil, "{knobs:?}");
            assert_eq!((&tuned.user_data, &tuned.root_uavs), (&stock.user_data, &stock.root_uavs), "{knobs:?}: the same bindings");
            validate(&tuned.dxil);
        }
        validate(&stock.dxil);
        // Off (another program's scope), the translation is the stock one.
        let off = host(true, true, || {
            crate::scope::with_cell(&lower::TEST_HOST_WAVE32, Some(false), || {
                let _h = by_hash::enter_hash(HASH);
                with_scope(HASH + 1, W32, || super::super::emit_program(&empty_container(), &s.native, &s.p, &s.st, &s.io, &s.res))
            })
        });
        assert_eq!(off.unwrap().0.dxil, stock.dxil);
    }

    /// The floor pads the declaration of a program with group memory and moves nothing else; a
    /// program that declares its wave itself refuses the declared-wave knob.
    #[test]
    fn the_floor_pads_the_group_memory() {
        let s = sample(true);
        let (stock, stock_wave, _) = lowered(&s, None);
        assert_eq!(stock_wave, Some(64), "one console wave with group memory declares its wave");
        let floor = AmdKnobs { lds_floor_dwords: Some(1024), ..AmdKnobs::default() };
        let (tuned, wave, o) = lowered(&s, Some(floor));
        assert_eq!(wave, stock_wave);
        assert_eq!((o.lds_floor, o.refusal, o.lds_before, o.lds_after), (Applied::Done, None, 128, 1024));
        assert_ne!(tuned.dxil, stock.dxil);
        validate(&tuned.dxil);
        let (_, _, o) = lowered(&s, Some(W32));
        assert_eq!((o.declared_wave, o.refusal), (Applied::Refused, Some(Refusal::GroupOverWave)));
        let (_, _, o) = lowered(&s, Some(W64));
        assert_eq!((o.declared_wave, o.refusal), (Applied::Refused, Some(Refusal::SameAsDeclared)));
    }

    /// A group of 32 threads declared 64 lanes only for its group memory takes waves of 32 in its
    /// DXIL alone: the lowering sees the stock size, the bindings stay, and it validates.
    #[test]
    fn a_one_wave_group_declared_for_its_group_memory_takes_the_other_size() {
        let s = sample_of(true, 32);
        let (stock, stock_wave, _) = lowered(&s, None);
        assert_eq!(stock_wave, Some(64), "one console wave with group memory declares its wave");
        let (tuned, wave, o) = lowered(&s, Some(W32));
        assert_eq!(wave, stock_wave, "the forms see the stock wave");
        assert_eq!((o.declared_wave, o.refusal), (Applied::Done, None));
        assert_ne!(tuned.dxil, stock.dxil);
        assert_eq!((&tuned.user_data, &tuned.root_uavs), (&stock.user_data, &stock.root_uavs), "the same bindings");
        validate(&tuned.dxil);
        let (_, _, o) = lowered(&s, Some(W64));
        assert_eq!(o.refusal, Some(Refusal::SameAsDeclared));
    }

    /// This file keys B alone: it is a new-work source, in B's digest, and in no other part's.
    #[test]
    fn this_file_keys_the_tuning_alone() {
        let me = include_str!("tune.rs");
        assert!(crate::new_work_sources().contains(&me));
        assert!(!crate::sources().contains(&me) && !crate::sibling_sources().contains(&me));
        let parts = crate::NewWorkPart::ALL.map(|p| *crate::new_work_code(p));
        assert!(parts[2] != parts[0] && parts[2] != parts[1]);
    }

    // ---- review waves 0-2 [b1] and [keys] ----

    /// A knob marked done in a form the translator left, ending in the stock program's bytes,
    /// is no sibling: every vector is checked against the stock translation, not only the pass
    /// knobs (split joins per lane on a pre-RDNA 4 card, the per-lane fallback).
    #[test]
    fn a_translation_with_the_stock_bytes_is_no_sibling() {
        let per_lane = AmdKnobs { split_joins: Some(SplitJoins::PerLane), ..AmdKnobs::default() };
        let done = TuneOutcome { split_joins: Applied::Done, ..TuneOutcome::default() };
        assert_eq!(after_translation(&per_lane, &done, true), Some(Refusal::NothingApplied));
        assert_eq!(after_translation(&per_lane, &done, false), None);
        assert_eq!(after_translation(&W32, &done, false), Some(Refusal::NothingApplied), "the wave never reached");
        let refused = TuneOutcome { refusal: Some(Refusal::OwnBarriers), ..done };
        assert_eq!(after_translation(&per_lane, &refused, false), Some(Refusal::OwnBarriers));
    }

    /// Every refusal met is kept for the black box, not only the first.
    #[test]
    fn every_refusal_is_kept_beside_the_first() {
        OUTCOME.set(TuneOutcome::default());
        refused(Knob::DeclaredWave, Refusal::AlreadyDeclared);
        lds_floor(128, 1024, true, true, false);
        let o = OUTCOME.get();
        assert_eq!(o.refusal, Some(Refusal::AlreadyDeclared));
        let bit = |r: Refusal| 1u32 << (r.code() - 1);
        assert_eq!(o.refusals, bit(Refusal::AlreadyDeclared) | bit(Refusal::OwnBarriers));
        assert_eq!(Refusal::FellBack.code(), REFUSALS as u16, "a new refusal goes last");
        assert_eq!(Refusal::GroupOverWave.code(), 23, "the codes before stay (2026-12-28)");
        assert_eq!(Refusal::SameAsProcess.code(), 20, "the codes before stay");
        OUTCOME.set(TuneOutcome::default());
    }

    /// The key of a vector that cannot take effect is an error, never the stock digest.
    #[test]
    fn a_tuned_key_that_cannot_take_effect_is_refused() {
        assert_eq!(host(false, true, || rules_for_amd_tuned(&[], W32)), Err(Refusal::NotAmd));
        assert_eq!(host(true, false, || rules_for_amd_tuned(&[], W32)), Err(Refusal::PartOff));
        assert_eq!(host(true, true, || rules_for_amd_tuned(&[], AmdKnobs::default())), Err(Refusal::Empty));
        assert_eq!(host(true, true, || rules_for_amd_tuned(&[], W32)), Err(Refusal::TranslationFailed));
        let widened = AmdKnobs { split_joins: Some(SplitJoins::Widened), ..AmdKnobs::default() };
        let r = crate::scope::with_cell(&lower::TEST_AMD_SPLIT_JOINS, Some(true), || host(true, true, || rules_for_amd_tuned(&[], widened)));
        assert!(matches!(r, Err(Refusal::WidenedOnRdna4 | Refusal::SplitJoinsSwitch)), "{r:?}");
    }

    /// `ds_swizzle` and the permutes are cross-lane, not group memory: the floor's guard does not
    /// count them.
    #[test]
    fn cross_lane_ds_ops_are_no_group_memory() {
        const S_ENDPGM: u32 = 0xBF81_0000;
        // ds_swizzle_b32 v1, v0; ds_write_b32 v0, v0
        let swizzle = [0x36 << 26 | 0x35 << 18, 1 << 24];
        let write = [0x36 << 26 | 0x0d << 18, 0];
        let names = |words: &[u32]| {
            let code: Vec<u8> = words.iter().chain([&S_ENDPGM]).flat_map(|w| w.to_le_bytes()).collect();
            let p = ir::build(&code, true, 8).expect("ir::build");
            p.blocks.iter().flat_map(|b| b.insts.iter()).map(|i| (i.name().to_owned(), lower::uses_group_memory(i))).collect::<Vec<_>>()
        };
        let s = names(&swizzle);
        assert!(s.iter().any(|(n, _)| n == "ds_swizzle_b32"), "{s:?}");
        assert!(s.iter().all(|(_, uses)| !uses), "{s:?}");
        let w = names(&write);
        assert!(w.iter().any(|(n, uses)| n == "ds_write_b32" && *uses), "{w:?}");
    }

    /// With C2 on too, the floor stays: the trim keeps a floored program's declaration whole
    /// (`lds_trim.rs` `Kept::TunedFloor`), so the translation is the one made with C2 off.
    #[test]
    fn the_trim_keeps_a_tuned_floor() {
        let s = sample(true);
        let floor = AmdKnobs { lds_floor_dwords: Some(MAX_LDS_FLOOR_DWORDS), ..AmdKnobs::default() };
        let (alone, _, o) = lowered(&s, Some(floor));
        assert_eq!((o.lds_floor, o.lds_after), (Applied::Done, u32::from(MAX_LDS_FLOOR_DWORDS)));
        let (with_trim, _, o) = with_new_work(crate::emit::NEW_WORK_TUNE | NEW_WORK_LDS_TRIM, || {
            crate::scope::with_cell(&lower::TEST_HOST_WAVE32, Some(false), || {
                let was = TEST_AMD.replace(Some(true));
                let _h = by_hash::enter_hash(HASH);
                let before = OUTCOME.replace(TuneOutcome::default());
                let emit = || super::super::emit_program(&empty_container(), &s.native, &s.p, &s.st, &s.io, &s.res);
                let (shader, wave) = with_scope(HASH, floor, emit).expect("translates");
                TEST_AMD.set(was);
                (shader, wave, OUTCOME.replace(before))
            })
        });
        assert_eq!(o.lds_floor, Applied::Done);
        assert_eq!(with_trim.dxil, alone.dxil, "the trim undid the floor");
    }

    // ---- the pass set (wave 5, the plan's §5b) ----

    fn set(s: OptSet) -> AmdKnobs {
        AmdKnobs { opt_set: Some(s), ..AmdKnobs::default() }
    }

    /// The list is design-px §2.1's, holds no pass it must never hold, and every set keeps AMD's
    /// default passes.
    #[test]
    fn the_pass_sets_are_the_designs_and_never_hold_a_banned_pass() {
        assert_eq!(OPT_SETS, [0, 0x500E_08FF, 0x5008_007F, 0x0004_08FF]);
        let amd = super::super::AMD_SHADER_OPT;
        for s in OptSet::ALL {
            assert_eq!(s.passes() & NEVER_IN_A_SET, 0, "{s:?}");
            assert_eq!(s.passes() & amd, amd, "{s:?} keeps AMD's default");
            assert_ne!(s.passes(), amd, "{s:?} is no stock word");
            assert_eq!(OptSet::of_index(s.index()), Some(s));
            // Its index in bits 29-30 alone, and back.
            let k = set(s);
            assert_eq!(k.word(), s.index() << 29);
            assert_eq!(AmdKnobs::from_word(k.word()), Ok(k));
            assert_eq!(k.knobs().collect::<Vec<_>>(), [Knob::OptSet]);
            // In place of the process word, whatever it is; never an inexact bit.
            assert_eq!(k.pass_word(amd), s.passes());
            assert_eq!(k.pass_word(u32::MAX), s.passes());
            assert!(k.has_pass_word() && !AmdKnobs::default().has_pass_word());
        }
        // The halves together with BARRIERS are the wide set.
        assert_eq!(OptSet::AluSide.passes() | OptSet::GuardSide.passes() | crate::emit::bitcode::opt::BARRIERS, OptSet::Wide.passes());
        assert_eq!(OPT_SETS.len(), OptSet::ALL.len() + 1);
        // The pass knobs add their passes to the set's word.
        let both = AmdKnobs { passes: pass(Knob::DomLoads), ..set(OptSet::AluSide) };
        assert_eq!(both.pass_word(amd), OptSet::AluSide.passes() | crate::emit::bitcode::opt::DOM_LOADS);
        // The kind, and it is offered to pixel programs.
        assert_eq!(Knob::OptSet.kind(), KIND_OPT_SET);
        assert!(!Knob::OptSet.compute_only() && Knob::OptSet.needs_check());
        assert_eq!((Knob::OptSet.pass_index(), Knob::OptSet.pass_bits()), (None, 0));
    }

    /// `emit::shader_opt` gives the set's word inside the program's own scope, with the part on,
    /// on an AMD card, and the process word everywhere else.
    #[test]
    fn shader_opt_gives_the_sets_word_inside_its_scope_alone() {
        let amd = super::super::AMD_SHADER_OPT;
        super::super::with_shader_opt(amd, || {
            for s in OptSet::ALL {
                for (on_amd, on) in [(true, true), (true, false), (false, true), (false, false)] {
                    host(on_amd, on, || {
                        let want = if on_amd && on { s.passes() } else { amd };
                        with_scope(HASH, set(s), || {
                            assert_eq!(super::super::shader_opt(), want, "{s:?} no hash yet: amd {on_amd} on {on}");
                            let _h = by_hash::enter_hash(HASH);
                            assert_eq!(super::super::shader_opt(), want, "{s:?} amd {on_amd} on {on}");
                            let _other = by_hash::enter_hash(HASH + 1);
                            assert_eq!(super::super::shader_opt(), amd, "another program");
                        });
                        assert_eq!(super::super::shader_opt(), amd, "out of the scope");
                        assert_eq!(passes_in_scope(), None, "no scope: none");
                    });
                }
            }
            // A pixel stage keeps the process word's sampler waterfall bit with a set in force.
            host(true, true, || {
                with_scope(HASH, set(OptSet::Wide), || {
                    assert!(!sampler_waterfall(false, false));
                    assert!(sampler_waterfall(true, false), "no drop knob: as read");
                });
            });
        });
    }

    /// The set is refused where its word is the process word or the process word is inexact,
    /// is done in compute and pixel programs alike, and goes to the black box in place 7.
    #[test]
    fn the_pass_set_is_refused_as_the_process_word_or_beside_an_inexact_one() {
        let amd = super::super::AMD_SHADER_OPT;
        for s in OptSet::ALL {
            for compute in [true, false] {
                let o = pass_outcome(&set(s), amd, compute, false);
                assert_eq!((o.opt_set, o.refusal), (Applied::Done, None), "{s:?} compute {compute}");
                assert_eq!((o.pass_base, o.pass_word), (amd, s.passes()));
            }
            let o = pass_outcome(&set(s), s.passes(), true, false);
            assert_eq!((o.opt_set, o.refusal), (Applied::Refused, Some(Refusal::SameAsProcess)), "{s:?}");
            let o = pass_outcome(&set(s), amd | super::super::FAST_FP, false, false);
            assert_eq!(o.refusal, Some(Refusal::FastFloat), "{s:?}");
            // `after_translation` asks the set to be done.
            assert_eq!(after_translation(&set(s), &TuneOutcome::default(), false), Some(Refusal::NothingApplied));
            assert_eq!(after_translation(&set(s), &TuneOutcome { opt_set: Applied::Done, ..TuneOutcome::default() }, true), Some(Refusal::NothingApplied), "the stock bytes");
            assert_eq!(after_translation(&set(s), &TuneOutcome { opt_set: Applied::Done, ..TuneOutcome::default() }, false), None);
        }
        // A pass knob beside a set is weighed against the set's word.
        let k = AmdKnobs { passes: pass(Knob::DomLoads), ..set(OptSet::Wide) };
        let o = pass_outcome(&k, amd, false, false);
        assert_eq!((o.opt_set, o.applied(Knob::DomLoads), o.refusal), (Applied::Done, Applied::Done, None));
        // The black box's lanes.
        let refused = TuneOutcome { opt_set: Applied::Refused, ..TuneOutcome::default() };
        let done = TuneOutcome { opt_set: Applied::Done, ..TuneOutcome::default() };
        let lanes = |outcome| TuneNote { program: HASH, knobs: 0, amd: true, failed: false, outcome }.pass_lanes();
        assert_eq!((lanes(done), lanes(refused)), (1 << 7, 1 << 15));
        assert_eq!(Refusal::SameAsProcess.words(), "the same as the process pass set");
    }

    /// Each set, through the lowering of the synthetic compute programs: the translation is made
    /// and passes the validator.
    #[test]
    fn every_pass_set_translates_and_validates() {
        super::super::with_shader_opt(super::super::AMD_SHADER_OPT, || {
            for lds in [false, true] {
                let s = sample(lds);
                for k in OptSet::ALL.map(set) {
                    let (tuned, _, _) = lowered(&s, Some(k));
                    validate(&tuned.dxil);
                    let with_knob = AmdKnobs { passes: pass(Knob::HoistInvariant), ..k };
                    validate(&lowered(&s, Some(with_knob)).0.dxil);
                }
            }
        });
    }

    /// The set's word reaches the emitter: under a process word of no passes, a set's translation
    /// is not the stock one, and is byte-equal to the stock translation made with the set's word
    /// as the process word (the synthetic programs give the same bytes under 0x7f and every set,
    /// so a test at AMD's default word alone would pass with the set never applied).
    #[test]
    fn a_pass_sets_translation_is_the_one_its_word_makes() {
        for lds in [false, true] {
            let s = sample(lds);
            let bare = super::super::with_shader_opt(0, || lowered(&s, None).0.dxil);
            for k in OptSet::ALL {
                let tuned = super::super::with_shader_opt(0, || lowered(&s, Some(set(k))).0.dxil);
                let as_process = super::super::with_shader_opt(k.passes(), || lowered(&s, None).0.dxil);
                assert_ne!(tuned, bare, "{k:?} lds {lds}: the set changed nothing");
                assert_eq!(tuned, as_process, "{k:?} lds {lds}: the set's own word");
            }
        }
    }

    /// Through the API: a container that does not parse is refused before the set is weighed; an
    /// NVIDIA card makes none.
    #[test]
    fn the_pass_set_is_refused_off_amd_and_with_the_part_off() {
        for s in OptSet::ALL {
            assert_eq!(host(false, true, || tuned_with(&[], set(s), true)).unwrap_err().refusal, Refusal::NotAmd);
            assert_eq!(host(true, false, || tuned_with(&[], set(s), true)).unwrap_err().refusal, Refusal::PartOff);
            assert_eq!(host(false, true, || rules_for_amd_tuned(&[], set(s))), Err(Refusal::NotAmd));
        }
    }

    // ---- the part knobs (2026-12-28, to-do item 11) ----

    /// Every part knob vector.
    fn all_parts() -> Vec<PartKnobs> {
        let mut all = Vec::new();
        for half in [None, Some(HalfForm::Alu), Some(HalfForm::Value), Some(HalfForm::Both)] {
            for guard in [None, Some(GuardForm::Off), Some(GuardForm::If), Some(GuardForm::GsIf)] {
                for overhaul in 0..8u8 {
                    for one_exit in [None, Some(ExitForm::Exit), Some(ExitForm::Loop), Some(ExitForm::All)] {
                        for uniform in [None, Some(UniformReads::ScalarReads), Some(UniformReads::HelperOwn), Some(UniformReads::Both)] {
                            all.push(PartKnobs { half, guard, overhaul, one_exit, uniform });
                        }
                    }
                }
            }
        }
        all
    }

    fn parts(p: PartKnobs) -> AmdKnobs {
        AmdKnobs { parts: p, ..AmdKnobs::default() }
    }

    const GUARD_IF: PartKnobs = PartKnobs { guard: Some(GuardForm::If), ..PartKnobs::NONE };

    /// The part knobs ride in the floor's bits over its top with the flag; every older word keeps
    /// its meaning (the floor's top 8192 too), the keep-rolled bits stay reserved, and a vector
    /// with a floor and a part knob is refused before any translation.
    #[test]
    fn the_part_knobs_round_trip_in_the_floors_spare_values() {
        for p in all_parts() {
            for other in [AmdKnobs::default(), W32, set(OptSet::GuardSide), AmdKnobs { passes: pass(Knob::DomLoads), ..AmdKnobs::default() }] {
                let k = AmdKnobs { parts: p, ..other };
                let w = k.word();
                assert_eq!(AmdKnobs::from_word(w), Ok(k), "{k:?}");
                if !p.is_empty() {
                    assert_eq!(w & PART_FLAG_BIT, PART_FLAG_BIT, "{p:?}");
                    assert_ne!(w & PART_BITS, 0, "{p:?}");
                    assert!(w >> 6 & 0x3fff > u32::from(MAX_LDS_FLOOR_DWORDS), "{p:?}: a value the floor never had");
                }
                assert_eq!(k.knobs().filter(|n| n.part_index().is_some()).count(), Knob::PARTS.iter().filter(|n| !p.only(**n).is_empty()).count());
            }
        }
        // The floor's top is still the floor; every other floor too.
        for f in [1, 640, MAX_LDS_FLOOR_DWORDS] {
            let k = AmdKnobs { lds_floor_dwords: Some(f), ..AmdKnobs::default() };
            assert_eq!(AmdKnobs::from_word(k.word()), Ok(k));
        }
        // The keep-rolled bits (K5, gated): refused.
        for kr in [1u32, 2, 3] {
            assert_eq!(AmdKnobs::from_word(PART_FLAG_BIT | kr << (9 + 6)), Err(Refusal::Reserved), "{kr}");
        }
        assert_eq!(PART_BITS & PART_FLAG_BIT, 0);
        // A floor and a part knob: no word, refused.
        let both = AmdKnobs { lds_floor_dwords: Some(64), parts: GUARD_IF, ..AmdKnobs::default() };
        assert_eq!(refused_before(&both, true, true, true, true, false), Some(Refusal::Reserved));
        assert_eq!(refused_before(&parts(GUARD_IF), true, true, true, true, false), None);
    }

    /// Each part's `takes` gives the knob's form inside the tuned scope of its program alone, with
    /// the part on and an AMD host; the switch's answer everywhere else (here: off).
    #[test]
    fn a_part_knob_takes_effect_in_its_programs_scope_alone_on_amd() {
        use crate::emit::amd_speed::overhaul;
        use crate::emit::bitcode::opt::{guard_sel, half_value, helper_own};
        use crate::emit::{half_alu, one_exit, scalar_reads};
        let all = PartKnobs {
            half: Some(HalfForm::Both),
            guard: Some(GuardForm::GsIf),
            overhaul: OVERHAUL_SHARED_BOUNDS | OVERHAUL_SCALAR_WRAP,
            one_exit: Some(ExitForm::Loop),
            uniform: Some(UniformReads::Both),
        };
        let seen = || {
            (
                half_alu::takes(HASH),
                half_value::takes(HASH),
                guard_sel::takes(HASH),
                overhaul::transforms_now(HASH),
                overhaul::overhaul_key_for(HASH).is_some(),
                one_exit::takes(HASH),
                scalar_reads::takes(HASH),
                helper_own::takes(HASH),
            )
        };
        let stock = seen();
        assert_eq!(stock, (false, false, None, Vec::new(), false, None, false, false), "the tests' switches are off");
        for (amd, on) in [(true, true), (true, false), (false, true), (false, false)] {
            host(amd, on, || {
                with_scope(HASH, parts(all), || {
                    let want = (
                        true,
                        true,
                        Some(guard_sel::FORM_GS | guard_sel::FORM_IF),
                        vec![overhaul::SHARED_BOUNDS, overhaul::SCALAR_WRAP],
                        true,
                        Some(one_exit::FORM_LOOP),
                        true,
                        true,
                    );
                    assert_eq!(seen(), if amd && on { want } else { stock.clone() }, "amd {amd} on {on}");
                    // Another program in the scope: its switch's answers.
                    assert_eq!(guard_sel::takes(HASH + 1), None);
                    assert!(!half_alu::takes(HASH + 1));
                });
                assert_eq!(seen(), stock, "out of the scope");
            });
        }
        // The off form takes a program the switch names out of it, in its scope alone.
        let off = PartKnobs { guard: Some(GuardForm::Off), ..PartKnobs::NONE };
        let named = guard_sel::Switch::Programs(vec![(HASH, guard_sel::FORM_GS)]);
        guard_sel::with_switch(named, || {
            host(true, true, || {
                assert_eq!(guard_sel::takes(HASH), Some(guard_sel::FORM_GS));
                with_scope(HASH, parts(off), || assert_eq!(guard_sel::takes(HASH), None));
            })
        });
        // No native 16-bit operations: the half forms take nothing.
        let half = PartKnobs { half: Some(HalfForm::Both), ..PartKnobs::NONE };
        crate::scope::with_cell(&TEST_NATIVE_16BIT, Some(Some(false)), || {
            host(true, true, || with_scope(HASH, parts(half), || assert!(!half_alu::takes(HASH) && !half_value::takes(HASH))))
        });
    }

    /// A part knob is refused before any translation where its form is the switch's already, the
    /// half forms without native 16-bit operations, and the overhaul on a program that fell back.
    #[test]
    fn a_part_knob_is_refused_where_it_is_the_default_or_cannot_run() {
        let at = |p: PartKnobs, stock: &PartStock, native16: bool| {
            let mut o = TuneOutcome::default();
            part_outcome(&p, stock, native16, &mut o);
            o
        };
        let none = PartStock::default();
        let p = |f: fn(&mut PartKnobs)| {
            let mut k = PartKnobs::NONE;
            f(&mut k);
            k
        };
        // Done against a part that takes nothing today.
        for k in all_parts().into_iter().filter(|k| !k.is_empty() && k.guard != Some(GuardForm::Off)) {
            let o = at(k, &none, true);
            assert_eq!(o.refusal, None, "{k:?}");
            for knob in Knob::PARTS {
                let want = if k.only(knob).is_empty() { Applied::NotAsked } else { Applied::Done };
                assert_eq!(o.applied(knob), want, "{k:?} {knob:?}");
            }
        }
        // The off form against a part that takes nothing: the stock form.
        assert_eq!(at(p(|k| k.guard = Some(GuardForm::Off)), &none, true).refusal, Some(Refusal::SameAsDefault));
        // The default's form already.
        let gs_if = PartStock { guard: Some(GuardForm::GsIf.form().unwrap()), ..PartStock::default() };
        assert_eq!(at(p(|k| k.guard = Some(GuardForm::GsIf)), &gs_if, true).refusal, Some(Refusal::SameAsDefault));
        assert_eq!(at(p(|k| k.guard = Some(GuardForm::If)), &gs_if, true).refusal, None);
        let exit = PartStock { one_exit: Some(ExitForm::Exit.form()), ..PartStock::default() };
        assert_eq!(at(p(|k| k.one_exit = Some(ExitForm::Exit)), &exit, true).refusal, Some(Refusal::SameAsDefault));
        assert_eq!(at(p(|k| k.one_exit = Some(ExitForm::Loop)), &exit, true).refusal, None);
        let alu = PartStock { half_alu: true, ..PartStock::default() };
        assert_eq!(at(p(|k| k.half = Some(HalfForm::Alu)), &alu, true).refusal, Some(Refusal::SameAsDefault));
        assert_eq!(at(p(|k| k.half = Some(HalfForm::Both)), &alu, true).refusal, None, "the value form is new");
        assert_eq!(at(p(|k| k.half = Some(HalfForm::Alu)), &none, false).refusal, Some(Refusal::No16BitOps));
        let sr = PartStock { scalar_reads: true, ..PartStock::default() };
        assert_eq!(at(p(|k| k.uniform = Some(UniformReads::ScalarReads)), &sr, true).refusal, Some(Refusal::SameAsDefault));
        assert_eq!(at(p(|k| k.uniform = Some(UniformReads::Both)), &sr, true).refusal, None);
        // The overhaul: the same set in another order is the default; a fallen-back program never.
        use crate::emit::amd_speed::overhaul::{LOOP_CAPS, SHARED_BOUNDS};
        let row = PartStock { overhaul: vec![SHARED_BOUNDS, LOOP_CAPS], ..PartStock::default() };
        let both = p(|k| k.overhaul = OVERHAUL_LOOP_CAPS | OVERHAUL_SHARED_BOUNDS);
        assert_eq!(at(both, &row, true).refusal, Some(Refusal::SameAsDefault));
        assert_eq!(at(p(|k| k.overhaul = OVERHAUL_SHARED_BOUNDS), &row, true).refusal, None, "loop caps taken out");
        let fell = PartStock { fell_back: true, ..PartStock::default() };
        assert_eq!(at(p(|k| k.overhaul = OVERHAUL_SHARED_BOUNDS), &fell, true).refusal, Some(Refusal::FellBack));
        // Every refusal is kept, and the black box's lanes say which knob.
        let o = at(PartKnobs { half: Some(HalfForm::Alu), guard: Some(GuardForm::Off), ..PartKnobs::NONE }, &none, false);
        let bit = |r: Refusal| 1u32 << (r.code() - 1);
        assert_eq!(o.refusals, bit(Refusal::No16BitOps) | bit(Refusal::SameAsDefault));
        let note = TuneNote { program: HASH, knobs: 0, amd: true, failed: true, outcome: o };
        assert_eq!(note.part_lanes(), 1 << 8 | 1 << 9);
        let done = at(GUARD_IF, &none, true);
        assert_eq!(TuneNote { outcome: done, ..note }.part_lanes(), 1 << 1);
    }

    /// The part knobs are refused off AMD and with the part off, and their key is never the stock
    /// one: a program's key inside its scope names the knob, and outside it is the stock key.
    #[test]
    fn a_part_knob_is_refused_off_amd_and_keys_its_program_alone() {
        for p in [GUARD_IF, PartKnobs { overhaul: OVERHAUL_SCALAR_WRAP, ..PartKnobs::NONE }] {
            assert_eq!(host(false, true, || tuned_with(&[], parts(p), true)).unwrap_err().refusal, Refusal::NotAmd);
            assert_eq!(host(true, false, || tuned_with(&[], parts(p), true)).unwrap_err().refusal, Refusal::PartOff);
            assert_eq!(host(false, true, || rules_for_amd_tuned(&[], parts(p))), Err(Refusal::NotAmd));
        }
        // The rules digest's feed (`feed`) carries the scope's word, flag and all, for its program
        // alone.
        host(true, true, || {
            assert_eq!(scoped(HASH), None, "no scope");
            with_scope(HASH, parts(GUARD_IF), || {
                assert_eq!(scoped(HASH).map(|k| k.word() & PART_FLAG_BIT), Some(PART_FLAG_BIT));
                assert_eq!(scoped(HASH + 1), None, "another program");
            });
        });
    }
}
// cmac-key:new-work-end
// cmac-key:sibling-end
