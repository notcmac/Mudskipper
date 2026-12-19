//! 2026-12-17. One change per diagnostic against the GI-corrected Rev 9
//! control. Opt in only through a known RTX trial. The combination stays
//! experimental until two matched, visually correct drives support it.
type Pair = (&'static str, &'static str);
const QUEUE: &[Pair] = &[
    ("CMAC_REFLEX", "off"),
    ("CMAC_SWAP_BUFFERS", "3"),
    ("CMAC_SL_BUFFERS", "3"),
];
const STAGED: &[Pair] = &[("CMAC_TRIAL_STAGED", "1")];
const TABLES: &[Pair] = &[("CMAC_TRIAL_TABLES", "1")];
const BUNDLES: &[Pair] = &[("CMAC_TRIAL_BUNDLES", "1")];
const MEMORY: &[Pair] = &[
    ("CMAC_RT_SLAB_HEAPS", "1"),
    ("CMAC_TRIAL_SMALL_HEAPS", "1"),
    ("CMAC_BIND_SPARE_TRIM", "1"),
];
const EARLY: &[Pair] = &[("CMAC_REQUIRED_INLINE", "1")];
const FEED: &[Pair] = &[("CMAC_FEED_SHORT_WAIT", "1")];
const REFLECTIONS: &[Pair] = &[("CMAC_REV8", "compute,overlap")];
/// 2026-12-18. Build 13d's candidate on top of the combined trial: the
/// promoted bindings and the four promoted programs the pack carries in
/// `shader-replace\promoted` (the launcher's `CMAC_SHADER_REPLACE`), vodka
/// 0.7.7's translator for the rest. Level with vodka 0.7.7 on the owner's PC.
const PROMOTED: &[Pair] = &[
    ("CMAC_PROMOTE_BINDINGS", "1"),
    ("CMAC_PROMOTE_CBV_ROWS", "1"),
    ("CMAC_PROMOTE_TABLE_SRVS", "1"),
    ("CMAC_SHADER_OPT", "0xffffffff"),
    ("CMAC_LEGACY_MUL", "data"),
    ("CMAC_PROMOTE_REPLACED", "1"),
    ("CMAC_HEAP_PASS_OWN_SLOTS", "1"),
    ("CMAC_CONTAINER_INDEX", "1"),
    ("CMAC_LIGHT_ROLE_AT_MAKE", "1"),
    ("CMAC_SHADER_TRANSLATOR", "vodka077"),
];

/// 2026-12-19. What the ordinary RTX Play ("r16-play") leaves out of
/// [`PROMOTED`]: the switches that change what the picture's programs read.
/// The owner saw lit surfaces shimmer inside the first house on 13d's
/// candidate; its play log had a raw root view's host copy ending before the
/// code's reads (zeros read) and, from four minutes in, 124,928 refusals of a
/// run of view slots for vodka 0.7.7's bundles, each a dropped draw. Vodka
/// 0.8.1 (GPL-3.0-or-later) binds its promoted views in its own translator's
/// layout, which this tree does not carry; its translations are not 0.7.7's.
/// The optimiser mask and legacy multiply stay: vodka 0.8.1's NVIDIA default.
/// A named `r16-promoted` still runs the whole candidate.
const PROMOTED_PICTURE: &[&str] = &[
    "CMAC_PROMOTE_BINDINGS",
    "CMAC_PROMOTE_CBV_ROWS",
    "CMAC_PROMOTE_TABLE_SRVS",
    "CMAC_PROMOTE_REPLACED",
    "CMAC_SHADER_TRANSLATOR",
];

/// Apply after constructing the control. No duplicate key can shadow a
/// user setting in Extra, which is still applied last by the launcher.
fn apply(trial: &mut Vec<Pair>, values: &[Pair]) {
    for &(k, v) in values {
        if let Some(item) = trial.iter_mut().find(|r| r.0 == k) {
            item.1 = v;
        } else {
            trial.push((k, v));
        }
    }
}

/// 2026-12-17. No automatic user profile changes or lower render resolution.
pub(super) fn profile(mode: &str) -> Option<Vec<Pair>> {
    let mut trial = super::rev9_trial("r9-open")?;
    let option: &[Pair] = match mode {
        "r16-control" => &[],
        "r16-queue" => QUEUE,
        "r16-inline" => EARLY,
        "r16-staged" => STAGED,
        "r16-memory" => MEMORY,
        "r16-reflections" => REFLECTIONS,
        "r16-feed" => FEED,
        "r16-driver" => &[("CMAC_DRIVER_WARM", "1")],
        "r16-resident" => &[("CMAC_KEEP_GRAPHICS_PIPELINES", "1")],
        "r16-direct" => &[("CMAC_DEFER_LISTS", "0")],
        "r16-gi" => &[("CMAC_TRIAL_TRANSLATE", "gi")],
        "r16-signals" => &[("CMAC_TRIAL_TRANSLATE", "signals")],
        "r16-lighting" => &[("CMAC_TRIAL_TRANSLATE", "lighting")],
        "r16-geometry" => &[("CMAC_TRIAL_TRANSLATE", "geometry")],
        "r16-shadows" => &[("CMAC_TRIAL_TRANSLATE", "shadows")],
        "r16-tables" => TABLES,
        "r16-bundles" => BUNDLES,
        "r16-compact" => &[("CMAC_RT_COMPACT_PREBUILT", "1")],
        "r16-workers" => &[("CMAC_TRIAL_CORES", "1"), ("CMAC_CORES_BG", "1")],
        "r16-best" | "r16-trace" | "r16-promoted" | "r16-play" => {
            for group in [
                QUEUE,
                STAGED,
                TABLES,
                BUNDLES,
                EARLY,
                FEED,
                MEMORY,
                REFLECTIONS,
            ] {
                apply(&mut trial, group);
            }
            if mode == "r16-trace" {
                apply(
                    &mut trial,
                    &[
                        ("CMAC_PREP_TIMELINE", "1"),
                        ("CMAC_TRACE_WORK", "1"),
                        ("CMAC_HITCH_MS", "35"),
                        ("CMAC_ASYNC_COMPUTE", "report"),
                        (
                            "CMAC_REV5",
                            "guard,pso,stream,index,bindings,packets,ranges,sweep,chain,samplers,recording,states,warmup,streaming,gaps,sizes,pad,slmarkers,trace,sample",
                        ),
                    ],
                );
            }
            if mode == "r16-play" {
                let kept: Vec<Pair> = PROMOTED.iter().copied().filter(|p| !PROMOTED_PICTURE.contains(&p.0)).collect();
                apply(&mut trial, &kept);
            }
            if mode == "r16-promoted" { PROMOTED } else { &[] }
        }
        _ => return None,
    };
    apply(&mut trial, option);
    Some(trial)
}

#[test]
fn same_picture_and_clock_for_the_control_and_candidates() {
    for mode in [
        "control",
        "queue",
        "inline",
        "staged",
        "memory",
        "reflections",
        "feed",
        "driver",
        "resident",
        "direct",
        "gi",
        "signals",
        "lighting",
        "geometry",
        "shadows",
        "workers",
        "best",
        "trace",
        "compact",
        "tables",
        "bundles",
        "promoted",
        "play",
    ] {
        let v = profile(&format!("r16-{mode}")).unwrap();
        for (i, (k, _)) in v.iter().enumerate() {
            assert!(v[..i].iter().all(|t| t.0 != *k));
        }
        // 2026-12-17. The shared RTX handoff applies K before the per-trial overrides.
        assert_eq!(
            v.iter()
                .find(|t| t.0 == "CMAC_DLSS_PRESET")
                .map_or(super::TRIAL_PRESET, |t| t.1),
            "K"
        );
        for pair in [
            ("CMAC_FRAME_RATE", "uncapped"),
            ("CMAC_FRAME_GENERATION", "off"),
            ("CMAC_SHARPENING", "0.2"),
            ("CMAC_UPSCALER_SCALE", "quality"),
        ] {
            assert!(v.contains(&pair), "{mode}: {pair:?}");
        }
        assert_eq!(v.contains(&("CMAC_PREP_TIMELINE", "1")), mode == "trace");
        assert_eq!(
            v.contains(&("CMAC_REFLEX", "off")),
            matches!(mode, "queue" | "best" | "trace" | "promoted" | "play")
        );
    }
    assert!(profile("r16-unknown").is_none());
    assert_eq!(profile("r16-control"), super::rev9_trial("r9-open"));
}

/// 2026-12-18. Build 13d's candidate: the combined trial the rig measured,
/// with the promoted bindings, programs and vodka 0.7.7's translator over it.
#[test]
fn the_promoted_candidate_is_the_combined_trial_with_its_switches() {
    let v = profile("r16-promoted").unwrap();
    let best = profile("r16-best").unwrap();
    for pair in [
        ("CMAC_PROMOTE_BINDINGS", "1"),
        ("CMAC_PROMOTE_CBV_ROWS", "1"),
        ("CMAC_PROMOTE_TABLE_SRVS", "1"),
        ("CMAC_SHADER_OPT", "0xffffffff"),
        ("CMAC_LEGACY_MUL", "data"),
        ("CMAC_PROMOTE_REPLACED", "1"),
        ("CMAC_HEAP_PASS_OWN_SLOTS", "1"),
        ("CMAC_CONTAINER_INDEX", "1"),
        ("CMAC_LIGHT_ROLE_AT_MAKE", "1"),
        ("CMAC_SHADER_TRANSLATOR", "vodka077"),
        // The rig's profile under it (option3.env).
        ("CMAC_REV9", "demand,shadows,lead"),
        ("CMAC_REV9_DEPTH", "1"),
        ("CMAC_REV9_MESH", "1"),
        ("CMAC_SHARPENING", "0.2"),
        ("CMAC_REFLEX", "off"),
        ("CMAC_VSYNC", "0"),
        ("CMAC_FRAME_RATE", "uncapped"),
    ] {
        assert!(v.contains(&pair), "{pair:?}");
    }
    // Everything else as the combined trial has it, and nothing of its dropped.
    let changed = |k: &str| PROMOTED.iter().any(|p| p.0 == k);
    for pair in &best {
        assert!(changed(pair.0) || v.contains(pair), "{pair:?}");
    }
    assert_eq!(v.len(), best.len() + PROMOTED.iter().filter(|p| !best.iter().any(|b| b.0 == p.0)).count());
    // The folder of the promoted programs is the launcher's own, not a trial value.
    assert!(!v.iter().any(|p| p.0 == "CMAC_SHADER_REPLACE"));
}

/// 2026-12-19. The ordinary RTX Play: 13d's candidate without the switches
/// that change what its programs read ([`PROMOTED_PICTURE`]), so this tree's
/// translator and no promoted bindings; every other switch as 13d has it.
#[test]
fn the_play_mode_is_the_promoted_candidate_without_its_picture_switches() {
    let play = profile("r16-play").unwrap();
    let promoted = profile("r16-promoted").unwrap();
    for key in PROMOTED_PICTURE {
        assert!(!play.iter().any(|p| p.0 == *key), "{key}");
        assert!(promoted.iter().any(|p| p.0 == *key), "{key}");
    }
    for pair in &promoted {
        assert!(PROMOTED_PICTURE.contains(&pair.0) || play.contains(pair), "{pair:?}");
    }
    for pair in [("CMAC_SHADER_OPT", "0xffffffff"), ("CMAC_LEGACY_MUL", "data"), ("CMAC_HEAP_PASS_OWN_SLOTS", "1")] {
        assert!(play.contains(&pair), "{pair:?}");
    }
}