//! The title's culling on the card never runs without its pipelines
//! (`CMAC_CULL_FIRST`, on; `0` or `off` turns it off).
//!
//! Each frame the title builds a depth pyramid (`CS_InitDepthPyramid3x3`,
//! `CS_DepthPyramid2`/`4`, `PS_DownsampleMinDepth`), resets its counts
//! (`CS_InitBatchCullDispatchArgs`, `CS_BatchCullInitArgs`,
//! `CS_InitTotalCulledMeshlets`, `CS_ClearCulledMeshletOffsets`,
//! `CS_AllocBatchCSCullOutput`) and culls (`CS_BatchCullMeshlets` and its
//! forms, `CS_Prop_`/`Tree_`/`Grass_`/`Slod_`/`Simple_BatchCull`,
//! `CS_Visibility`, `CS_CullMaskPass`) into the counts its indirect mesh
//! dispatches read. One of them dropped leaves those draws with another
//! frame's counts: trees and objects flicker in and out. So a pipeline with
//! one of these programs is waited for in full (`crate::pipeline::make`'s
//! `ready`, past an opt-in frame budget, `CMAC_PIPELINE_WAIT_MS`, until
//! `CMAC_PIPELINE_WAIT_MOST_S` gives up on a hung compile), and
//! `CMAC_SKIP_PIPELINES` does not skip it.
//!
//! In this tree the default path already waits for every pipeline where the
//! title's watchdog is fed, compute ones included; what this adds is the
//! pixel stage of the pyramid past an opt-in budget, the culling chain past
//! `CMAC_SKIP_PIPELINES`, and builds whose watchdog is not known.

use std::sync::OnceLock;

/// The program name a shader container carries (`group:Name_hash`, ending
/// in `_Wrapped` in the container), as DropItLikeItsHot reads it.
pub(crate) fn program_name(container: &[u8]) -> Option<&str> {
    const END: &[u8] = b"_Wrapped";
    let at = container.windows(END.len()).position(|w| w == END)?;
    let start = container[..at]
        .iter()
        .rposition(|&b| !(b.is_ascii_alphanumeric() || b == b'_' || b == b':'))
        .map_or(0, |i| i + 1);
    (at - start >= 4).then(|| std::str::from_utf8(&container[start..at]).ok()).flatten()
}

/// A program name without its group (`group:`) and its hash suffix (`_445ed429`).
fn bare(name: &str) -> &str {
    let name = name.rsplit(':').next().unwrap_or(name);
    match name.rsplit_once('_') {
        Some((head, tail)) if tail.len() == 8 && tail.bytes().all(|b| b.is_ascii_hexdigit()) => head,
        _ => name,
    }
}

/// Whether the program named `name` builds the depth pyramid, resets the
/// culling's counts or culls (DropItLikeItsHot's `Role::chain`).
pub(crate) fn in_chain(name: &str) -> bool {
    let n = bare(name);
    let has = |s: &str| n.contains(s);
    has("DepthPyramid")
        || has("DownsampleMinDepth")
        || has("HiZ")
        || has("Hiz")
        || has("BatchCull")
        || has("CullMeshlets")
        || has("CulledMeshlet")
        || has("BatchCSCull")
        || has("BatchNoCull")
        || has("CullMaskPass")
        || n == "CS_Visibility"
}

/// Whether the pixel program named `name` draws tattoos and other decorations onto a character's
/// skin or clothes: `PS_BakeDecorations_*` (322 programs of the title's) or
/// `PS_DecorationBlend_*` (17). It draws once, as the character loads, and which of them a
/// character needs shows only then, so all are waited for in full (`crate::pipeline::make`'s
/// `lasting`).
fn decorates(name: &str) -> bool {
    name.contains("PS_BakeDecorations_") || name.contains("PS_DecorationBlend_")
}

/// What a `stage` shader with `container` is by its name, looked for once: part of the culling
/// chain (compute and pixel programs only, as DropItLikeItsHot; never with the switch off), and
/// one that [`decorates`].
pub(crate) fn marks(stage: &str, container: &[u8]) -> (bool, bool) {
    if !matches!(stage, "compute" | "pixel") {
        return (false, false);
    }
    let name = program_name(container);
    (on() && name.is_some_and(in_chain), stage == "pixel" && name.is_some_and(decorates))
}

/// Whether a `CMAC_CULL_FIRST` value leaves it on: all but `0` and `off`.
fn on_for(value: Option<&str>) -> bool {
    !value.is_some_and(|v| {
        let v = v.trim();
        v == "0" || v.eq_ignore_ascii_case("off")
    })
}

/// `CMAC_CULL_FIRST`, read once and said once.
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = on_for(std::env::var("CMAC_CULL_FIRST").ok().as_deref());
        tracing::info!(on, "culling: the title's culling chain waits for its pipelines and is never skipped (CMAC_CULL_FIRST)");
        on
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // (A neutral group and program name, not one of the title's; 2026-12-10.)
    #[test]
    fn names_are_read_from_the_container() {
        assert_eq!(
            program_name(b"\0\x01some_group:CS_ExampleResolve_a56bfb9c_Wrapped\0"),
            Some("some_group:CS_ExampleResolve_a56bfb9c")
        );
        assert_eq!(program_name(b"nothing here"), None);
    }

    #[test]
    fn the_chain_is_known_by_name() {
        for n in [
            "g:CS_InitDepthPyramid3x3_0123abcd",
            "CS_DepthPyramid4",
            "PS_DownsampleMinDepth",
            "CS_InitBatchCullDispatchArgs",
            "CS_BatchCullInitArgs",
            "CS_InitTotalCulledMeshlets",
            "CS_ClearCulledMeshletOffsets",
            "CS_AllocBatchCSCullOutput",
            "x:CS_BatchCullMeshlets_Prev_deadbeef",
            "CS_Tree_BatchCull",
            "CS_Visibility",
            "CS_CullMaskPass",
        ] {
            assert!(in_chain(n), "{n}");
        }
        for n in ["CS_LodBlend", "CS_ExampleResolve", "PS_Visibility2", "CS_Tonemap_0123abcd"] {
            assert!(!in_chain(n), "{n}");
        }
        assert_eq!(marks("compute", b"a:CS_Tree_BatchCull_0123abcd_Wrapped"), (on(), false));
        assert_eq!(marks("vertex", b"a:CS_Tree_BatchCull_0123abcd_Wrapped"), (false, false));
    }

    /// Every form of a character's decorations by its name, and no other pixel program.
    #[test]
    fn a_character_s_decorations_are_known_whichever_program_draws_them() {
        let forms = (0..16).flat_map(|n| {
            [format!("g:PS_BakeDecorations_{n:04b}_583f45fe"), format!("PS_DecorationBlend_{n:04b}_ff00f5de")]
        });
        for form in forms.chain(["PS_BakeDecorations_0656b4af".to_owned()]) {
            let container = format!("DXBC..\0{form}_Wrapped\0..");
            assert_eq!(marks("pixel", container.as_bytes()), (false, true), "{form}");
            assert_eq!(marks("mesh", container.as_bytes()), (false, false), "{form}");
        }
        for name in ["PS_DeferredTextured_c5fd36bb", "PS_Decal_Dynamic_Forward_0123abcd", "PS_Bake"] {
            assert!(!marks("pixel", format!("DXBC..\0{name}_Wrapped\0..").as_bytes()).1, "{name}");
        }
    }

    /// The switch.
    #[test]
    fn on_unless_0_or_off() {
        assert!(on_for(None));
        assert!(on_for(Some("1")));
        assert!(on_for(Some("")));
        assert!(!on_for(Some("0")));
        assert!(!on_for(Some(" OFF ")));
    }
}
