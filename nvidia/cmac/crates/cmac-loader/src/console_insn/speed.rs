//! The AMD speed plan's sc-streaming-23: the traps [`super::Op::tally`] lumps
//! into "other" counted apart (`extrq` and `insertq`, each in its immediate
//! and its register form, and the rest), and the immediate `extrq` made a
//! call to native code where it first faults, as `insertq` already is
//! ([`super::insertq_thunk::patch_extrq`]).
//!
//! Nothing here is on unless the app asks ([`set_console_speed`]), which it
//! does only on an AMD card with `CMAC_AMD_W0_COUNTERS` (the counts) or
//! `CMAC_AMD_EXTRQ_THUNK` (the thunk). Unasked, the trap handler reads one
//! word more and does what it did.

use super::{Field, Op};
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering::Relaxed};

/// The mode's bits: the traps counted apart; the immediate `extrq` patched.
const COUNT: u8 = 1;
const EXTRQ_THUNK: u8 = 2;

/// The mode the app set (0, the old way, unless asked).
static MODE: AtomicU8 = AtomicU8::new(0);

/// The counts' slots, in [`ConsoleTrapStats`]'s order.
const EXTRQ_IMM: usize = 0;
const EXTRQ_REG: usize = 1;
const INSERTQ_IMM: usize = 2;
const INSERTQ_REG: usize = 3;
const OTHER: usize = 4;
const SPLITS: usize = 5;

/// Traps of [`super::KINDS`]'s "other", by [`split`] (with the mode's count bit only).
static SPLIT: [AtomicU64; SPLITS] = [const { AtomicU64::new(0) }; SPLITS];

/// The traps "other" holds, counted apart since the app asked, and the
/// immediate `extrq` sites made calls. All 0 unless asked.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ConsoleTrapStats {
    /// `extrq xmm, imm, imm` executions done in software.
    pub extrq_imm: u64,
    /// `extrq xmm, xmm`.
    pub extrq_reg: u64,
    /// `insertq xmm, xmm, imm, imm` (each site's first, before its thunk).
    pub insertq_imm: u64,
    /// `insertq xmm, xmm`.
    pub insertq_reg: u64,
    /// The rest of "other": `rdpru`, `rdpid`, `clwb`, a replaced `clwb`.
    pub other: u64,
    /// Immediate `extrq` sites made a call to their thunk.
    pub extrq_thunks: u64,
    /// Immediate `extrq` sites left to emulation (each tried once).
    pub extrq_refused: u64,
}

/// Asks for the counts (`count`) and the immediate `extrq`'s thunk
/// (`extrq_thunk`), before title code runs. The app calls it only when one
/// is asked for, on an AMD card; (false, false) is the old way.
pub fn set_console_speed(count: bool, extrq_thunk: bool) {
    MODE.store(mode(count, extrq_thunk), Relaxed);
}

/// The mode word, pure.
const fn mode(count: bool, extrq_thunk: bool) -> u8 {
    (if count { COUNT } else { 0 }) | if extrq_thunk { EXTRQ_THUNK } else { 0 }
}

/// Whether the immediate `extrq` is patched where it faults.
pub(super) fn extrq_thunk() -> bool {
    MODE.load(Relaxed) & EXTRQ_THUNK != 0
}

/// The counts so far (the run's totals).
pub fn console_trap_stats() -> ConsoleTrapStats {
    let n = |i: usize| SPLIT[i].load(Relaxed);
    #[cfg(windows)]
    let (extrq_thunks, extrq_refused) = super::insertq_thunk::extrq_sites();
    #[cfg(not(windows))]
    let (extrq_thunks, extrq_refused) = (0, 0);
    ConsoleTrapStats {
        extrq_imm: n(EXTRQ_IMM),
        extrq_reg: n(EXTRQ_REG),
        insertq_imm: n(INSERTQ_IMM),
        insertq_reg: n(INSERTQ_REG),
        other: n(OTHER),
        extrq_thunks,
        extrq_refused,
    }
}

/// The slot of [`SPLIT`] `op`'s trap adds to: None for those with a counter
/// of their own ([`Op::tally`] not 3).
const fn split(op: Op) -> Option<usize> {
    match op {
        Op::Clzero { .. }
        | Op::ZeroLoop { .. }
        | Op::Monitorx
        | Op::Mwaitx
        | Op::Patched { .. } => None,
        Op::Extrq { field: Field::Immediate { .. }, .. } => Some(EXTRQ_IMM),
        Op::Extrq { field: Field::Register(_), .. } => Some(EXTRQ_REG),
        Op::Insertq { field: Field::Immediate { .. }, .. } => Some(INSERTQ_IMM),
        Op::Insertq { field: Field::Register(_), .. } => Some(INSERTQ_REG),
        Op::Rdpru | Op::Rdpid { .. } | Op::Clwb { .. } | Op::Replaced => Some(OTHER),
    }
}

/// Counts `op`'s trap apart, when asked (the handler's one more read).
#[inline]
pub(super) fn counted(op: Op) {
    if MODE.load(Relaxed) & COUNT == 0 {
        return;
    }
    if let Some(i) = split(op) {
        SPLIT[i].fetch_add(1, Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_split_is_what_other_held() {
        let imm = Field::Immediate { len: 8, index: 0 };
        let ops = [
            Op::Clzero { addr32: false },
            Op::ZeroLoop { limit: 1 },
            Op::Rdpru,
            Op::Rdpid { reg: 0 },
            Op::Monitorx,
            Op::Mwaitx,
            Op::Clwb { plain: true },
            Op::Extrq { dst: 1, field: imm },
            Op::Extrq { dst: 1, field: Field::Register(2) },
            Op::Insertq { dst: 1, src: 2, field: imm },
            Op::Insertq { dst: 1, src: 2, field: Field::Register(3) },
            Op::Replaced,
            Op::Patched { mwaitx: false },
            Op::Patched { mwaitx: true },
        ];
        for op in ops {
            // Every trap of "other" is in one slot, and only those.
            assert_eq!(split(op).is_some(), op.tally() == 3, "{op:?}");
        }
        assert_eq!(split(Op::Extrq { dst: 0, field: imm }), Some(EXTRQ_IMM));
        assert_eq!(split(Op::Insertq { dst: 0, src: 0, field: Field::Register(0) }), Some(INSERTQ_REG));
    }

    /// Unasked (the default, and any card but AMD's): nothing counted and no
    /// `extrq` patched.
    #[test]
    fn unasked_nothing_is_counted_or_patched() {
        assert_eq!(mode(false, false), 0);
        assert_eq!(mode(true, false), COUNT);
        assert_eq!(mode(false, true), EXTRQ_THUNK);
        assert_eq!(MODE.load(Relaxed), 0, "never set in the tests");
        assert!(!extrq_thunk());
        let before = console_trap_stats();
        counted(Op::Extrq { dst: 1, field: Field::Immediate { len: 8, index: 0 } });
        counted(Op::Rdpru);
        assert_eq!(console_trap_stats(), before);
        assert_eq!(before, ConsoleTrapStats::default());
    }
}
