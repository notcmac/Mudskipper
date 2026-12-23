//! The self-tuning shaders' one owner (2026-12-23, the learning plan's §2.4, F4): the saved
//! verdicts, the program under test, the one gate for every live use of a variant, the one pick
//! contract and the one variant id. Written before B2-B8 are coded so they code against one
//! contract; here only the types and the signatures, with no behaviour: nothing is tuned, read,
//! written or started, and [`current`] gives back the original.
//!
//! The parts that come here, each by its own lane: `siblings` (B2), `check/` (B3), `file` and
//! `carry` (B5), `sched` (B6), `live` (B8), `pack` (B7). The timing duel stays in
//! `cardzones::duel` (B4), which needs the private `Stamps`.
//!
//! Cache: NONE. Not in the translator; it moves no key.
//!
//! Whether the tuning runs at all: [`on`], from `crate::new_work` (`CMAC_TUNE`, held on every
//! card until its gate: off there, and then nothing here is asked).

// (The B lanes use these; the allowance goes with the first of them, B2.)
#![allow(dead_code)]

// B3: the exactness check on the card.
pub(crate) mod check;

use std::sync::atomic::AtomicU64;

/// Whether the tuning's machinery runs in this run: the tuning on, or the learned constants on
/// (they bring it in without B's knobs; `crate::new_work::tune_machinery`).
pub(crate) fn on() -> bool {
    crate::new_work::tune_machinery()
}

/// What makes a sibling differ from the original: one 64-bit id, the file's and the black
/// box's (events 862/863). Packed: `knobs` bits 0-31, `replacement` 32-39, `constants` 40-55,
/// `spare` 56-63.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub(crate) struct VariantId {
    /// B1's knob word (32 bits, its own packing; no replacement and no version in it).
    pub knobs: u32,
    /// A prebuilt folder chosen as a knob: 0 none, 1.. the folder's index in `shader_replace`'s
    /// list.
    pub replacement: u8,
    /// C1: the low 16 bits of the learned fields' hash, 0 none.
    pub constants: u16,
    /// Reserved, 0.
    pub spare: u8,
}

impl VariantId {
    /// The original program: every knob at rest.
    pub(crate) const ORIGINAL: VariantId = VariantId { knobs: 0, replacement: 0, constants: 0, spare: 0 };

    pub(crate) const fn pack(self) -> u64 {
        self.knobs as u64 | (self.replacement as u64) << 32 | (self.constants as u64) << 40 | (self.spare as u64) << 56
    }

    pub(crate) const fn unpack(v: u64) -> Self {
        VariantId { knobs: v as u32, replacement: (v >> 32) as u8, constants: (v >> 40) as u16, spare: (v >> 56) as u8 }
    }
}

/// The one state machine of a variant, stored in B5's record (`state` byte; its code). B2's
/// run-time view is derived from it, never stored apart. Codes 16 and up are bad: never used.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub(crate) enum Verdict {
    /// Nothing known yet.
    Untried = 0,
    /// Some compares passed, not enough yet.
    Checking = 1,
    /// Coverage reached over runs (200 compares, 3 scenes, 2 runs).
    Passed = 2,
    /// Passed, and the duel was won.
    Won = 3,
    /// Passed, but not faster.
    Lost = 4,
    /// Won, and the whole-frame check confirmed it: used from the first frame.
    Adopted = 5,
    /// 200 compares and 3 scenes in this run: a duel may run (with the check's tripwire), a
    /// choice may not. Not carried to the next run as such (it reads back as `Checking`).
    CheckedThisRun = 6,
    /// It differed: the detail is the first differing byte.
    BadDifferent = 16,
    /// The card or the compiler crashed with it.
    BadCrashed = 17,
    /// Refused (ABI, not made, over budget).
    BadRefused = 18,
    /// It won alone, and the whole-frame check dropped it.
    DroppedWholeFrame = 19,
}

impl Verdict {
    /// Never used again (on this card and driver).
    pub(crate) const fn is_bad(self) -> bool {
        self as u8 >= 16
    }

    /// May run live in a duel: checked in this run, or passed over runs.
    pub(crate) const fn may_duel(self) -> bool {
        matches!(self, Verdict::CheckedThisRun | Verdict::Passed | Verdict::Won | Verdict::Lost | Verdict::Adopted)
    }

    /// May be the program's choice.
    pub(crate) const fn may_be_chosen(self) -> bool {
        matches!(self, Verdict::Adopted)
    }

    /// Its code in the file.
    pub(crate) const fn code(self) -> u8 {
        self as u8
    }
}

/// Why a variant would run for real: every live use goes through [`may_run_live`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum LiveUse {
    /// Arm B of a timing duel (B4).
    DuelArm,
    /// Arm B of the whole-frame confirmation (B4).
    ConfirmArm,
    /// The program's choice, used from the first frame.
    Chosen,
}

/// The program under test (its container hash), 0 for none. Only `sched` (B6) sets it; the
/// check (B3) and the duel (B4) read it.
pub(crate) static ACTIVE: AtomicU64 = AtomicU64::new(0);

/// The one gate for every live use of a variant. A duel of a `CheckedThisRun` variant keeps
/// the check's tripwire on (one shadow check every 120 frames; a difference ends the duel and
/// marks it bad). Nothing may run live yet: no verdict is kept.
pub(crate) fn may_run_live(program: u64, variant: VariantId, why: LiveUse) -> bool {
    let _ = (program, variant, why);
    false
}

/// Which arm of a duel a dispatch was recorded as.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub(crate) enum Arm {
    Original = 0,
    Variant = 1,
}

/// What one dispatch of the program under test was recorded as (B4's `before` and `after`
/// take it): `(block << 1) | arm` read once, and the frame's low 32 bits.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Ticket {
    state: u64,
    frame: u32,
}

impl Ticket {
    pub(crate) const fn new(block: u32, arm: Arm, frame: u32) -> Self {
        Ticket { state: (block as u64) << 1 | arm as u64, frame }
    }

    pub(crate) const fn arm(&self) -> Arm {
        if self.state & 1 == 0 { Arm::Original } else { Arm::Variant }
    }

    pub(crate) const fn block(&self) -> u32 {
        (self.state >> 1) as u32
    }

    pub(crate) const fn frame(&self) -> u32 {
        self.frame
    }
}

/// The one pick: what program `program` runs with now, and the duel's ticket while it is under
/// test. It reads the duel's ticket only while [`ACTIVE`] is `program`, else the program's slot.
/// No slot exists yet: the original, no ticket, and nothing touched.
pub(crate) fn current<P>(program: u64, original: P) -> (P, Option<Ticket>) {
    let _ = program;
    (original, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_variant_id_is_64_bits_and_round_trips() {
        let v = VariantId { knobs: 0xdead_beef, replacement: 7, constants: 0xabcd, spare: 0x5a };
        assert_eq!(v.pack(), 0x5aab_cd07_dead_beef);
        assert_eq!(VariantId::unpack(v.pack()), v);
        assert_eq!(VariantId::ORIGINAL.pack(), 0);
    }

    #[test]
    fn the_verdicts_codes_and_rules() {
        assert!(Verdict::BadDifferent.is_bad() && Verdict::DroppedWholeFrame.is_bad() && !Verdict::Adopted.is_bad());
        assert!(Verdict::CheckedThisRun.may_duel() && !Verdict::CheckedThisRun.may_be_chosen());
        assert!(!Verdict::Checking.may_duel() && !Verdict::BadCrashed.may_duel());
        assert_eq!((Verdict::Adopted.code(), Verdict::BadRefused.code()), (5, 18));
    }

    /// With the tuning off nothing changes the pick, and nothing may run live (the plan's §0b.4,
    /// for this stub: no thread, file or pool exists to be made).
    #[test]
    fn off_the_pick_is_the_original() {
        let original = "pipeline";
        assert_eq!(current(42, original), (original, None));
        assert!(!may_run_live(42, VariantId::ORIGINAL, LiveUse::Chosen));
        assert_eq!(ACTIVE.load(std::sync::atomic::Ordering::Relaxed), 0);
        let t = Ticket::new(9, Arm::Variant, 3);
        assert_eq!((t.block(), t.arm(), t.frame()), (9, Arm::Variant, 3));
    }
}
