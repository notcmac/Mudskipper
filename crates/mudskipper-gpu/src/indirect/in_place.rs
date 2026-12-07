//! Indirect records executed where the title wrote them, without our clamp
//! pass (`MUD_INDIRECT_CLAMP`, engine exchange §3.2; larp's way: its
//! `draw.rs` executes the title's record in its host copy, and a clamp pass
//! per record "changed the counts of none").
//!
//! The clamps ([`super`], [`super::batch`]) guard against a record left as
//! garbage by a pass we dropped or translated wrongly: a draw of four
//! billion vertices runs until the driver resets. A replayed frame without
//! them was 1.96 ms shorter with the same picture (`docs/card-time.md`,
//! `--skip-clamps`: 218 batched passes, each behind a full wait).
//!
//! - unset (or anything else): every record clamped, as before.
//! - `title`: draws' and dispatches' records run in place while no pass
//!   that may write them was dropped lately: a dispatch without a host
//!   pipeline (still being made, or refused) or that could not be bound
//!   ([`writer_dropped`]). After one, every record is clamped again for
//!   [`QUIET`]. Passes left out on purpose (`MUD_LEAVE_OUT`, ours in place
//!   of the title's, the structure builder while it is off) do not count.
//! - `0`: draws' and dispatches' records always run in place.
//!
//! Either way some records stay clamped, because the clamp does more than
//! bound them there:
//!
//! - **mesh records**, unless `MUD_MESH_RECORD_FIX=1`: the title's terrain
//!   tessellation writes `(n, 0, 0)` records the clamp runs as `(n, 1, 1)`
//!   (`MUD_MESH_ONE_DIM`; on the host they would draw nothing: black
//!   beaches). With `MUD_MESH_RECORD_FIX=1` the translator patches that
//!   writer to store `(n, 1, 1)`, as larp does
//!   (`mudskipper_shader::emit::mesh_record_fix`, engine exchange stage 2b),
//!   and mesh records run in place too.
//! - **mesh records of programs split over host groups**: their counts are
//!   multiplied in the clamp (`MUD_MESH_SPLIT`).
//! - **dispatches on a card that runs no more than 65,535 groups in x**
//!   (anything but AMD's, unless `MUD_INDIRECT_WIDE_NVIDIA=1` or
//!   `MUD_INDIRECT_WIDE_INTEL=1`): the clamp
//!   cuts them to what the card runs.
//! - a record or count not 4-byte aligned in its host copy.
//!
//! What a record holds is ordered after its writer by the title's own wait
//! between them (every sync that waits for work is a full wait on the host,
//! `crate::list::syncs`), as in larp. Records run in place charge nothing
//! to the list's budget.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// How long after a dropped writer every record is clamped again
/// (`title`).
pub(crate) const QUIET: Duration = Duration::from_secs(2);

/// What `MUD_INDIRECT_CLAMP` asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    /// Every record clamped (unset, or any value but `title` and `0`, such
    /// as `1`: the default again since the 2026-12-06 evening merge, plan
    /// rule 1; Mudskipper(1) had made `title` the default without a
    /// recording).
    Clamp,
    /// In place while no writer was dropped lately (`title`).
    Title,
    /// In place always (`0`).
    Never,
}

// Unset clamps every record, as the module's doc says: since the 2026-12-06
// evening merge (plan rule 1: on by default only after an A/B on an AMD
// and an NVIDIA card). Mudskipper(1) read unset as `title`.
fn parse(value: Option<&str>) -> Mode {
    match value {
        // On by default again, as in the previous build (Mudskipper(1)), at the user's word: keep the previous build's switch settings on both engines (2026-12-07).
        None | Some("title") => Mode::Title,
        Some("0") => Mode::Never,
        _ => Mode::Clamp,
    }
}

pub(crate) fn mode() -> Mode {
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| {
        let mode = parse(std::env::var("MUD_INDIRECT_CLAMP").ok().as_deref());
        if mode != Mode::Clamp {
            tracing::info!(
                ?mode,
                wide = wide(),
                mesh_fix = mudskipper_shader::emit::mesh_record_fix(),
                "indirect draws' and dispatches' records run where the title wrote them, without our clamp \
                 (MUD_INDIRECT_CLAMP; mesh records stay clamped until MUD_MESH_RECORD_FIX's patch has applied; dispatches too \
                 where the card runs no more than 65,535 groups in x)"
            );
        }
        mode
    })
}

/// Whether the card runs indirect dispatches as wide as the clamp lets
/// them be (`super::widest`): AMD's, NVIDIA's with
/// `MUD_INDIRECT_WIDE_NVIDIA=1`, or Intel's with `MUD_INDIRECT_WIDE_INTEL=1`.
fn wide() -> bool {
    static WIDE: OnceLock<bool> = OnceLock::new();
    *WIDE.get_or_init(|| {
        crate::host::host().is_some_and(|h| {
            let on = std::env::var_os("MUD_INDIRECT_WIDE").is_none_or(|v| v != "0");
            on && super::wide_card(&h.device)
        })
    })
}

/// Whether mesh records run in place too: the translator stores the
/// tessellation's records as `(n, 1, 1)` (`MUD_MESH_RECORD_FIX=1`; off
/// unless set since the 2026-12-06 evening merge, plan rule 1; the shader
/// cache keys on it, so no translation of the writer made
/// without it is served). Only once the patch has applied this run
/// (`mudskipper_shader::emit::mesh_record_patched`: the writer, CalcChunkOffsets,
/// was seen with larp's key): until then, and for good if the title's
/// writer is another, mesh records stay clamped. Said once each way.
fn mesh_fix() -> bool {
    static SAID: [std::sync::atomic::AtomicBool; 2] =
        [const { std::sync::atomic::AtomicBool::new(false) }; 2];
    if !mudskipper_shader::emit::mesh_record_fix() {
        return false;
    }
    let applied = mudskipper_shader::emit::mesh_record_patched();
    if !SAID[usize::from(applied)].swap(true, Ordering::Relaxed) {
        if applied {
            tracing::info!("mesh records: the tessellation's writer patched (MUD_MESH_RECORD_FIX), its records run in place");
        } else {
            tracing::info!(
                "mesh records: clamped, the tessellation's writer not patched yet (MUD_MESH_RECORD_FIX;                  it stays so if the title's CalcChunkOffsets is not larp's)"
            );
        }
    }
    applied
}

fn start() -> Instant {
    static START: OnceLock<Instant> = OnceLock::new();
    *START.get_or_init(Instant::now)
}

/// When a writer was dropped last: milliseconds after [`start`], plus one
/// (0: never).
static LAST_DROP: AtomicU64 = AtomicU64::new(0);
/// Records run in place since the start (for the log).
static IN_PLACE: AtomicU64 = AtomicU64::new(0);

/// A pass that may write indirect records was not run (a dispatch without
/// a host pipeline, or not bound): with `title`, records are clamped again
/// for [`QUIET`].
pub(crate) fn writer_dropped() {
    if mode() != Mode::Title {
        return;
    }
    let at = start().elapsed().as_millis() as u64 + 1;
    if LAST_DROP.swap(at, Ordering::Relaxed) == 0 {
        tracing::info!(
            "a pass that may write indirect records was dropped: records clamped again until none has been for 2 s \
             (MUD_INDIRECT_CLAMP=title; told once)"
        );
    }
}

/// Whether no writer was dropped within [`QUIET`] of `now` (milliseconds
/// after [`start`]), the last at `last` (as [`LAST_DROP`]).
fn quiet(last: u64, now: u64) -> bool {
    last == 0 || now + 1 >= last + QUIET.as_millis() as u64
}

/// Whether a record of `kind` (PC numbering: 0 draw, 1 indexed draw, 2
/// dispatch, 10 mesh), of a mesh program split `split` ways, runs in place
/// under `mode` on a card that runs wide dispatches (`wide`) or not, with
/// the tessellation's mesh records fixed in the translator (`mesh`) or not,
/// with no writer dropped lately (`quiet`), its record and count at
/// `offsets`.
fn decide(mode: Mode, kind: u32, split: u32, wide: bool, mesh: bool, quiet: bool, offsets: (u64, Option<u64>)) -> bool {
    const DRAW: u32 = 0;
    const INDEXED: u32 = 1;
    const DISPATCH: u32 = 2;
    const MESH: u32 = 10;
    let aligned = offsets.0.is_multiple_of(4) && offsets.1.is_none_or(|c| c.is_multiple_of(4));
    let kind_ok = match kind {
        DRAW | INDEXED => true,
        DISPATCH => wide,
        MESH => mesh,
        _ => false,
    };
    let mode_ok = match mode {
        Mode::Clamp => false,
        Mode::Title => quiet,
        Mode::Never => true,
    };
    mode_ok && kind_ok && split == 1 && aligned
}

/// Whether the record of `kind` (as [`decide`]) at `offsets` in its host
/// copies runs in place, counted when it does.
pub(crate) fn runs(kind: u32, split: u32, offsets: (u64, Option<u64>)) -> bool {
    let mode = mode();
    if mode == Mode::Clamp {
        return false;
    }
    let quiet = quiet(LAST_DROP.load(Ordering::Relaxed), start().elapsed().as_millis() as u64);
    let runs = decide(mode, kind, split, wide(), mesh_fix(), quiet, offsets);
    if runs && IN_PLACE.fetch_add(1, Ordering::Relaxed) == 0 {
        tracing::info!("the first indirect record run in place (MUD_INDIRECT_CLAMP)");
    }
    runs
}

#[cfg(test)]
mod tests {
    use super::*;

    // Unset clamps since the 2026-12-06 evening merge (plan rule 1).
    #[test]
    fn the_switch_reads_title_and_zero_and_clamps_otherwise() {
        assert_eq!(parse(None), Mode::Title);
        assert_eq!(parse(Some("1")), Mode::Clamp);
        assert_eq!(parse(Some("")), Mode::Clamp);
        assert_eq!(parse(Some("title")), Mode::Title);
        assert_eq!(parse(Some("0")), Mode::Never);
    }

    #[test]
    fn mesh_records_and_narrow_dispatches_stay_clamped() {
        let at = (16, None);
        for mode in [Mode::Title, Mode::Never] {
            assert!(decide(mode, 0, 1, false, false, true, at));
            assert!(decide(mode, 1, 1, false, false, true, at));
            assert!(decide(mode, 2, 1, true, false, true, at));
            assert!(!decide(mode, 2, 1, false, false, true, at), "a card that cuts wide dispatches");
            assert!(!decide(mode, 10, 1, true, false, true, at), "mesh: (n, 0, 0) records");
            assert!(!decide(mode, 10, 4, true, false, true, at), "mesh split over host groups");
            assert!(!decide(mode, 0, 1, true, false, true, (18, None)), "not aligned");
            assert!(!decide(mode, 0, 1, true, false, true, (16, Some(6))), "count not aligned");
            assert!(decide(mode, 0, 1, true, false, true, (16, Some(8))));
        }
        assert!(!decide(Mode::Clamp, 0, 1, true, false, true, at));
    }

    #[test]
    fn mesh_records_run_in_place_with_the_record_fix() {
        let at = (16, None);
        for mode in [Mode::Title, Mode::Never] {
            assert!(decide(mode, 10, 1, true, true, true, at), "the writer fixed");
            assert!(decide(mode, 10, 1, false, true, true, at), "any card: mesh records are not cut to the card");
            assert!(!decide(mode, 10, 4, true, true, true, at), "still clamped: split over host groups");
            assert!(!decide(mode, 10, 1, true, true, true, (18, None)), "not aligned");
            assert!(!decide(mode, 2, 1, false, true, true, at), "dispatches still need a wide card");
        }
        assert!(!decide(Mode::Title, 10, 1, true, true, false, at), "a writer dropped lately");
        assert!(decide(Mode::Never, 10, 1, true, true, false, at));
        assert!(!decide(Mode::Clamp, 10, 1, true, true, true, at), "1 clamps all");
    }

    #[test]
    fn title_clamps_again_for_two_seconds_after_a_dropped_writer() {
        let at = (0, None);
        assert!(quiet(0, 5), "none dropped yet");
        assert!(!quiet(1_001, 1_000), "one just dropped");
        assert!(!quiet(1_001, 2_999));
        assert!(quiet(1_001, 3_000));
        assert!(!decide(Mode::Title, 0, 1, true, false, false, at));
        assert!(decide(Mode::Never, 0, 1, true, false, false, at), "0 does not look");
    }
}
