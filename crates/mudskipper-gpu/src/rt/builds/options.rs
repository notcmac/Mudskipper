//! Build options that may change while the title runs (2026-12-14):
//! `MUD_RT_FAST_TRACE` and `MUD_RT_COPY_ONE` A/B-able in every build
//! (`MUD_AB=<s>,MUD_RT_FAST_TRACE` and `MUD_AB=<s>,MUD_RT_COPY_ONE`), and
//! `MUD_RT_COMPACT_LONG` (on by default since 2026-12-14 (the user's drive 01:13 with the fps plan's switches: heavy traffic 36 → 43 fps, 1% low 10 → 21; the user: it felt really good); `0` or `off` turns it off; A/B-able).
//!
//! Fast trace by phase: on in a phase is every level (`1`); off is the mode
//! the variable says (`top` unset). A structure's size is told to the title
//! before it is built (the prebuild), possibly in the other phase, so while
//! `MUD_AB` names the switch the size told is the larger of both modes'
//! ([`size_flags`]); and an update keeps the fast-trace bits its source
//! was built with ([`update_flags`]): D3D12 asks an update to have its
//! source's build flags. Without `MUD_AB` naming it nothing changes.
//!
//! `MUD_RT_COMPACT_LONG=1`: host compaction (`MUD_RT_HOST_COMPACT`, on)
//! builds every bottom level built once with compaction allowed and asks
//! its compacted size; a level the title builds again at the same address
//! within [`super::MOVE_STILL_MS`] of the last build there never stands
//! still long enough to be compacted, and pays for both on every build.
//! With the switch such a short-lived level is built as the title asks
//! ([`long_lived`]); the others as before. The size told covers both
//! (compaction allowed may size larger). Pictures are the same: a compacted
//! structure is the same structure. Its memory: what is compacted is the
//! same set (those that stand still).

use super::inputs;

const FAST_TRACE: u32 = 0x4;
const FAST_BUILD: u32 = 0x8;

/// `Some(true)`: a phase of `MUD_AB` with fast trace for every level;
/// `Some(false)`: a phase without (the variable's mode); `None`: `MUD_AB`
/// does not name it.
pub(crate) fn fast_trace_phase() -> Option<bool> {
    crate::ab::pick("MUD_RT_FAST_TRACE")
}

/// Whether `MUD_AB` names `MUD_RT_FAST_TRACE` (the flags may change).
pub(crate) fn fast_trace_changes() -> bool {
    crate::ab::bit("MUD_RT_FAST_TRACE").is_some()
}

/// `MUD_RT_COPY_ONE`'s phase of `MUD_AB`, if it names it.
pub(crate) fn copy_one_phase() -> Option<bool> {
    crate::ab::pick("MUD_RT_COPY_ONE")
}

/// `MUD_RT_COMPACT_LONG` (on by default since 2026-12-14 (the user's drive 01:13 with the fps plan's switches: heavy traffic 36 → 43 fps, 1% low 10 → 21; the user: it felt really good);
/// `0` or `off` turns it off) or its phase of `MUD_AB`.
pub(crate) fn compact_long() -> bool {
    if let Some(on) = crate::ab::pick("MUD_RT_COMPACT_LONG") {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = wanted(std::env::var("MUD_RT_COMPACT_LONG").ok().as_deref());
        if on {
            tracing::info!("host ray tracing: only bottom levels not built again within 5 s are built for host compaction (MUD_RT_COMPACT_LONG)");
        }
        on
    })
}

/// `MUD_RT_COMPACT_LONG`'s text: on unset, off for `0` or `off`
/// ([`crate::switch::on_unless_off`]; on by default since 2026-12-14 (the user's drive 01:13 with the fps plan's switches: heavy traffic 36 → 43 fps, 1% low 10 → 21; the user: it felt really good)). Pure.
fn wanted(value: Option<&str>) -> bool {
    crate::switch::on_unless_off(value)
}

/// Whether `MUD_AB` names `MUD_RT_COMPACT_LONG` or it is on (sizes cover
/// both ways).
pub(crate) fn compact_long_may() -> bool {
    crate::ab::bit("MUD_RT_COMPACT_LONG").is_some() || compact_long()
}

/// The flag sets a structure may be built with, to size it by the largest:
/// `traced(false)` (the traced flags as the variable says, update bit off,
/// compaction allowed where `host_compacts` says: the one sized until now,
/// first), with fast trace for every level too (`traced(true)`) when
/// `fast_changes`, and each without compaction allowed too when
/// `compact_may` and host compaction adds it. Pure but for the closures.
pub(crate) fn size_flags(
    fast_changes: bool,
    compact_may: bool,
    traced: impl Fn(bool) -> u32,
    host_compacts: impl Fn(u32) -> bool,
) -> Vec<u32> {
    let mut bases = vec![traced(false) & !inputs::PERFORM_UPDATE];
    if fast_changes {
        bases.push(traced(true) & !inputs::PERFORM_UPDATE);
    }
    let mut out: Vec<u32> = Vec::new();
    let mut add = |f: u32| {
        if !out.contains(&f) {
            out.push(f);
        }
    };
    for base in bases {
        if host_compacts(base) {
            add(base | inputs::ALLOW_COMPACTION);
            if compact_may {
                add(base);
            }
        } else {
            add(base);
        }
    }
    out
}

/// The flags of an update of a source built with `source`: `flags` with
/// the source's fast-trace and fast-build bits (D3D12 asks an update to
/// have its source's build flags). Pure.
pub(crate) fn update_flags(flags: u32, source: u32) -> u32 {
    (flags & !(FAST_TRACE | FAST_BUILD)) | (source & (FAST_TRACE | FAST_BUILD))
}

/// Whether a bottom level built at an address last made at `last` (ms;
/// `None`: none there) at `now` is taken for long-lived: none there, or it
/// stood at least `still` ms. Pure.
pub(crate) fn long_lived(last: Option<u64>, now: u64, still: u64) -> bool {
    last.is_none_or(|at| now.saturating_sub(at) >= still)
}

/// Bottom levels built as the title asks for being short-lived
/// (`MUD_RT_COMPACT_LONG`), since the start.
pub(crate) static SHORT_LIVED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[cfg(test)]
mod tests {
    use super::*;

    /// `MUD_RT_COMPACT_LONG` on by default since 2026-12-14 (the user's drive 01:13 with the fps plan's switches: heavy traffic 36 → 43 fps, 1% low 10 → 21; the user: it felt really good).
    #[test]
    fn only_long_lived_levels_are_compacted_by_default() {
        assert!(wanted(None), "unset: on");
        assert!(wanted(Some("")) && wanted(Some("1")) && wanted(Some(" on ")));
        assert!(!wanted(Some("0")) && !wanted(Some(" off ")));
    }

    const TITLE: u32 = 0x8; // fast build asked

    fn traced(all: bool) -> u32 {
        // Bottom levels: the variable's mode leaves them as asked.
        if all { (TITLE | FAST_TRACE) & !FAST_BUILD } else { TITLE }
    }

    #[test]
    fn without_changes_the_size_is_the_one_as_built() {
        let sized = size_flags(false, false, traced, |_| false);
        assert_eq!(sized, vec![TITLE]);
        // Host compaction as before: with compaction allowed only.
        let sized = size_flags(false, false, |_| 0, |f| f == 0);
        assert_eq!(sized, vec![inputs::ALLOW_COMPACTION]);
    }

    #[test]
    fn with_changes_both_ways_are_sized() {
        let sized = size_flags(true, false, traced, |_| false);
        assert_eq!(sized, vec![TITLE, FAST_TRACE]);
        // Compaction may be left out: both, the one as built first.
        let sized = size_flags(false, true, |_| 0, |f| f == 0);
        assert_eq!(sized[0], inputs::ALLOW_COMPACTION);
        assert!(sized.contains(&0));
        assert_eq!(sized.len(), 2);
    }

    #[test]
    fn an_update_keeps_its_sources_speed() {
        assert_eq!(update_flags(FAST_TRACE | inputs::ALLOW_UPDATE | inputs::PERFORM_UPDATE, FAST_BUILD | inputs::ALLOW_UPDATE), FAST_BUILD | inputs::ALLOW_UPDATE | inputs::PERFORM_UPDATE);
        assert_eq!(update_flags(FAST_BUILD | inputs::ALLOW_UPDATE, FAST_TRACE), FAST_TRACE | inputs::ALLOW_UPDATE);
        assert_eq!(update_flags(inputs::ALLOW_UPDATE, 0), inputs::ALLOW_UPDATE);
    }

    #[test]
    fn levels_built_again_soon_are_short_lived() {
        assert!(long_lived(None, 10_000, 5_000));
        assert!(long_lived(Some(1_000), 6_000, 5_000));
        assert!(!long_lived(Some(2_000), 6_000, 5_000));
    }
}
