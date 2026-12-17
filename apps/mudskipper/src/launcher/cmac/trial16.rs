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
        "r16-best" | "r16-trace" => {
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
            &[]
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
            matches!(mode, "queue" | "best" | "trace")
        );
    }
    assert!(profile("r16-unknown").is_none());
    assert_eq!(profile("r16-control"), super::rev9_trial("r9-open"));
}
