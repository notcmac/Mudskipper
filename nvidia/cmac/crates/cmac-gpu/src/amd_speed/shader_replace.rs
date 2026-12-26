//! The AMD speed plan's `shader-replace` lane (`research/speed-plan/exec/lanes.md` section 4, row 11):
//! its black-box codes 772-779 (`mudskipper_blackbox::schema::reserved_events`), recorded through
//! [`super::event`]; its switches through [`super::switch`] or [`super::Switch`], its counters behind
//! [`super::w0::on`]. Empty at the registry's step 0 (2026-12-26): the lane adds its logic here.

/// This lane's rows on the `CMAC_CARD_TIMES` costs line ([`super::card_rows`]): none; at each
/// report, the `CMAC_AMD_RGP_MARKS` counts' line (sc-everything-16, with `CMAC_AMD_W0_COUNTERS`).
pub fn card_rows(frames: f64, _rows: &mut Vec<super::CardRow>) {
    rgp_marks::report_now(frames);
}

/// sc-everything-16 (F0178): `CMAC_AMD_RGP_MARKS`, cmac's "ours:" marks without the card timer
/// and the title's PIX markers as ANSI, for AMD's GPU profiler (profiling only, off by default).
pub mod rgp_marks;

/// p08-a1: the multi-record mesh `ExecuteIndirect` micro-test (test code only, never in the exe;
/// `#[ignore]`, run by hand on an AMD card). It gates p08-s7 (`CMAC_AMD_EI_MERGE`).
#[cfg(test)]
mod ei_micro;

// ---------------------------------------------------------------------------------------------
// sc-gpu-06 (F0114): `CMAC_AMD_RT_REPLACE_ONLY`, a per-hash allow list next to
// `crate::shader_replace`'s `AMD_LEFT_OUT`. On an AMD card the seven ray-walking replacements are
// left out by default (the translation runs); this puts back only the ones it names, 36f0
// (GatherAlphaVBuffer_WithFar) by default, and never the two that hung (3592, b58e). Off by default;
// on any other card it is not read at all, so an NVIDIA run's choices and identity are as before.
// ---------------------------------------------------------------------------------------------

/// The switch: an on word (`1`, `on`, `true`, `yes`) takes [`RT_REPLACE_ONLY_DEFAULT`]; a list of
/// 16-digit hashes (comma separated) takes those of `AMD_LEFT_OUT` it names, the hung two excepted.
pub const RT_REPLACE_ONLY: &str = "CMAC_AMD_RT_REPLACE_ONLY";

/// What an on word puts back: GatherAlphaVBuffer_WithFar (gate-a2-joins: its wave32 replacement
/// allocates the same 120 VGPRs as the translation, no scratch).
pub const RT_REPLACE_ONLY_DEFAULT: &str = "36f04a4ed0ad1d9b";

/// Never put back by this switch: the programs whose replacement hung or faulted AMD cards
/// (`AMD_LEFT_OUT`'s note). `CMAC_AMD_RT_REPLACE=1` is still the way to put all seven back.
pub const RT_REPLACE_NEVER: [&str; 2] = ["3592426e3e9142d8", "b58eb3ca6ee46427"];

/// Black-box code: the switch read (once). aux = programs taken; p0..p2 = the first three taken
/// (hash as u64, 0 for none); p3 = `pack_u32x2(taken, refused)`.
pub const EV_RT_REPLACE_ONLY: u16 = 772;
/// Black-box code: a taken program's replacement first handed out (once per program, its
/// pipeline is made from it next). aux = 1; p0 = the hash; p1 = taken so far.
pub const EV_RT_REPLACE_TAKEN: u16 = 773;

/// The allow list as read: the programs taken, and the names refused (not a left-out hash, a hung
/// one, or not a hash).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct RtOnly {
    pub taken: Vec<String>,
    pub refused: Vec<String>,
}

fn off_word(v: &str) -> bool {
    matches!(v.to_ascii_lowercase().as_str(), "" | "0" | "off" | "false" | "no" | "none")
}

fn on_word(v: &str) -> bool {
    matches!(v.to_ascii_lowercase().as_str(), "1" | "on" | "true" | "yes")
}

/// [`rt_replace_only`] with the card, the value and the left-out set given (pure, for the tests).
/// Not an AMD card, unset or an off word: nothing taken.
pub fn rt_replace_only_for(amd: bool, value: Option<&str>, left_out: &[&str]) -> RtOnly {
    let mut out = RtOnly::default();
    let Some(value) = value.filter(|_| amd).map(str::trim) else {
        return out;
    };
    if off_word(value) {
        return out;
    }
    let names: Vec<String> = if on_word(value) {
        vec![RT_REPLACE_ONLY_DEFAULT.to_owned()]
    } else {
        value.split(',').map(|h| h.trim().to_ascii_lowercase()).filter(|h| !h.is_empty()).collect()
    };
    for h in names {
        let ok = h.len() == 16
            && h.bytes().all(|b| b.is_ascii_hexdigit())
            && left_out.iter().any(|l| l.eq_ignore_ascii_case(&h))
            && !RT_REPLACE_NEVER.iter().any(|n| n.eq_ignore_ascii_case(&h));
        let list = if ok { &mut out.taken } else { &mut out.refused };
        if !list.contains(&h) {
            list.push(h);
        }
    }
    out
}

fn hash_word(h: &str) -> u64 {
    u64::from_str_radix(h, 16).unwrap_or(0)
}

static RT_ONLY: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();

/// The left-out programs put back in this run (`CMAC_AMD_RT_REPLACE_ONLY` on an AMD card; empty
/// by default and on every other card, where the variable is not read). Read once; when set it
/// says so once in the log (`rt replace only: hashes taken [...]`), as the black box's meta
/// `amd.replacement` and `speed.CMAC_AMD_RT_REPLACE_ONLY`, and as event 772.
pub fn rt_replace_only() -> &'static [String] {
    RT_ONLY.get_or_init(|| {
        if !super::amd() {
            return Vec::new();
        }
        let value = std::env::var(RT_REPLACE_ONLY).ok();
        if value.is_none() {
            return Vec::new();
        }
        let only = rt_replace_only_for(true, value.as_deref(), &crate::shader_replace::AMD_LEFT_OUT);
        let short: Vec<&str> = only.taken.iter().map(|h| &h[..4]).collect();
        let line = format!("rt replace only: hashes taken [{}]", short.join(", "));
        tracing::info!(taken = ?only.taken, refused = ?only.refused, "{line} ({RT_REPLACE_ONLY}, AMD only)");
        if !only.refused.is_empty() {
            tracing::warn!(
                refused = ?only.refused,
                "rt replace only: names refused (not one of the seven left out, or 3592/b58e, which hung)"
            );
        }
        mudskipper_blackbox::set_meta("amd.replacement", &line);
        crate::blackbox::note_speed_switch(RT_REPLACE_ONLY, !only.taken.is_empty());
        let word = |i: usize| only.taken.get(i).map_or(0, |h| hash_word(h));
        super::event(
            EV_RT_REPLACE_ONLY,
            only.taken.len().min(0x7fff) as u16,
            [
                word(0),
                word(1),
                word(2),
                mudskipper_blackbox::payload::pack_u32x2(only.taken.len() as u64, only.refused.len() as u64),
            ],
        );
        only.taken
    })
}

/// Whether `hash` of `stage` is in `taken` (a compute program, by the whole hash). Pure.
pub fn takes_in(taken: &[String], hash: &str, stage: &str) -> bool {
    stage == "compute" && taken.iter().any(|h| h.eq_ignore_ascii_case(hash))
}

/// `crate::shader_replace::entry`, for a program `AMD_LEFT_OUT` leaves out: whether this run puts
/// its replacement back ([`rt_replace_only`]). False (one cached read) unless the switch is on; the
/// first time per program it is true, it records event 773 and logs it.
pub fn rt_only_takes(hash: &str, stage: &str) -> bool {
    let taken = rt_replace_only();
    if !takes_in(taken, hash, stage) {
        return false;
    }
    static SEEN: std::sync::Mutex<Vec<u64>> = std::sync::Mutex::new(Vec::new());
    let word = hash_word(hash);
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if !seen.contains(&word) {
        seen.push(word);
        tracing::info!("rt replace only: {hash} replacement taken (first use; watch for a TDR or hang)");
        super::event(EV_RT_REPLACE_TAKEN, 1, [word, seen.len() as u64, 0, 0]);
    }
    true
}

#[cfg(test)]
mod rt_only_tests {
    use super::*;

    const LEFT: [&str; 7] = [
        "0873f80dd84a3c5c",
        "32ed072b9f845048",
        "3592426e3e9142d8",
        "36f04a4ed0ad1d9b",
        "b58eb3ca6ee46427",
        "f22a76fcb967ee59",
        "f607780aa8e502d0",
    ];

    #[test]
    fn rt_only_off_and_non_amd_take_nothing() {
        // Not an AMD card: nothing, whatever is set (the NVIDIA path is the old one).
        for v in [None, Some("1"), Some("36f04a4ed0ad1d9b"), Some("on")] {
            assert_eq!(rt_replace_only_for(false, v, &LEFT), RtOnly::default(), "{v:?}");
        }
        // AMD, unset or an off word: nothing.
        for v in [None, Some(""), Some("0"), Some("off"), Some("false"), Some("no"), Some("none")] {
            assert_eq!(rt_replace_only_for(true, v, &LEFT), RtOnly::default(), "{v:?}");
        }
        // With nothing taken, no left-out program comes back, so `entry` decides as before.
        for h in LEFT {
            assert!(!takes_in(&[], h, "compute"));
        }
    }

    #[test]
    fn rt_only_takes_36f0_and_never_the_hung_two() {
        let on = rt_replace_only_for(true, Some("1"), &LEFT);
        assert_eq!(on.taken, vec![RT_REPLACE_ONLY_DEFAULT.to_owned()]);
        assert!(on.refused.is_empty());
        let named = rt_replace_only_for(true, Some(" 36F04A4ED0AD1D9B, 3592426e3e9142d8,b58eb3ca6ee46427,6d7fe7745ab9c6d8,xyz,36f04a4ed0ad1d9b"), &LEFT);
        assert_eq!(named.taken, vec!["36f04a4ed0ad1d9b".to_owned()]);
        assert_eq!(named.refused.len(), 4, "{named:?}");
        assert!(takes_in(&named.taken, "36f04a4ed0ad1d9b", "compute"));
        assert!(takes_in(&named.taken, "36F04A4ED0AD1D9B", "compute"));
        assert!(!takes_in(&named.taken, "36f04a4ed0ad1d9b", "pixel"));
        assert!(!takes_in(&named.taken, "3592426e3e9142d8", "compute"));
        assert_eq!(hash_word("36f04a4ed0ad1d9b"), 0x36f0_4a4e_d0ad_1d9b);
    }

    #[test]
    fn rt_only_left_out_list_matches_the_engines() {
        assert_eq!(crate::shader_replace::AMD_LEFT_OUT, LEFT);
        for n in RT_REPLACE_NEVER {
            assert!(LEFT.contains(&n));
        }
        assert!(plan_codes_are_this_lanes());
    }

    fn plan_codes_are_this_lanes() -> bool {
        (772..=779).contains(&EV_RT_REPLACE_ONLY)
            && (772..=779).contains(&EV_RT_REPLACE_TAKEN)
            && super::super::plan_code(EV_RT_REPLACE_ONLY)
            && super::super::plan_code(EV_RT_REPLACE_TAKEN)
    }
}

// ---------------------------------------------------------------------------------------------
// sc-gpu-21 (F0116): `CMAC_AMD_6D7F_HEAP_MERGE`, 6d7f's heap-merge build. In the RaytraceVBuffer
// replacement (`shaders/replace/6d7fe7745ab9c6d8.compute.hlsl`) each view a lane indexes by its own
// heap index is read in one waterfall (a loop over the wave's first pending index) where AMD's
// compiler made one waterfall, with its own descriptor load, for each read. The build
// (`target/shader-replace/amd-heap-6d7f/`, the source with the define) is taken by
// `crate::shader_replace` in place of the program's own, on an AMD card with the switch on.
// Off by default; never read on another card, so an NVIDIA run's files and identity are as before.
// ---------------------------------------------------------------------------------------------

/// The switch (an on word: `1`, `on`, `true`, `yes`).
pub const HEAP_MERGE_6D7F: &str = "CMAC_AMD_6D7F_HEAP_MERGE";

/// RGA gfx1100 on the two builds (2026-12-26, the default 6d7f replacement and the define's
/// build, both heaps): the waterfall loops (a back branch over a readfirstlane and a descriptor
/// load) before and after. VGPRs 123 both; descriptor loads 147 -> 67.
pub const HEAP_MERGE_WATERFALLS: (u32, u32) = (101, 21);

/// Black-box code: the switch read on an AMD card with it set (once, when the replacement folder
/// is read). aux = [`HeapMerge::code`]; p0 = the program's hash; p1 = taken (0/1); p2 = its wide
/// heap's build taken too (0/1); p3 = `pack_u32x2(W, W')`, [`HEAP_MERGE_WATERFALLS`].
pub const EV_HEAP_MERGE_6D7F: u16 = 774;

/// What became of the heap-merge build (event 774's aux).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeapMerge {
    /// The build is the program's now (and its wide heap's, where the program has one).
    Taken,
    /// No build in the folder (or none for the wide heap where the program has a wide build).
    NoBuild,
    /// The build's bindings or 16-bit types are not the program's.
    Bindings,
    /// The folder has no 6d7f replacement.
    NoReplacement,
    /// `CMAC_AMD_REGS_6D7F` is on too: its register-step build stays, one change at a time.
    RegsOn,
}

impl HeapMerge {
    pub const fn code(self) -> u16 {
        match self {
            Self::Taken => 1,
            Self::NoBuild => 2,
            Self::Bindings => 3,
            Self::NoReplacement => 4,
            Self::RegsOn => 5,
        }
    }
}

/// Whether the heap-merge build is wanted, the card and the switch given; the switch is read
/// only on an AMD card (pure, for the tests).
pub fn heap_merge_6d7f_for(amd: bool, asked: impl FnOnce() -> bool) -> bool {
    amd && asked()
}

/// Whether this run takes 6d7f's heap-merge build: `CMAC_AMD_6D7F_HEAP_MERGE` on an AMD card.
/// Off by default; on any other card the variable is not read. Read once, so the folder's
/// identity and the files agree.
pub fn heap_merge_6d7f() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| heap_merge_6d7f_for(super::amd(), || super::switch(HEAP_MERGE_6D7F)))
}

/// The log line the plan row names (`amd.replacement` + "6d7f heap merge: on, waterfalls W -> W'").
pub fn heap_merge_line(why: HeapMerge, wide: bool) -> String {
    let (w, w2) = HEAP_MERGE_WATERFALLS;
    match why {
        HeapMerge::Taken => format!(
            "6d7f heap merge: on, waterfalls {w} -> {w2} (RGA gfx1100; amd-heap-6d7f{})",
            if wide { ", both heaps" } else { "" }
        ),
        why => format!("6d7f heap merge: asked, not used ({why:?}), waterfalls {w}"),
    }
}

/// Says what became of the build: once in the log, as the black box's meta
/// `amd.replacement.6d7f` (its own key, so sc-gpu-06's `amd.replacement` line stays) and as event
/// 774. Called by `crate::shader_replace` only when [`heap_merge_6d7f`] is on.
pub fn note_heap_merge(program: &str, why: HeapMerge, wide: bool) {
    let line = heap_merge_line(why, wide);
    if why == HeapMerge::Taken {
        tracing::info!(program, wide, "{line} ({HEAP_MERGE_6D7F}, AMD only; the same reads and values)");
    } else {
        tracing::warn!(program, ?why, "{line} ({HEAP_MERGE_6D7F}, AMD only; the program's own build runs)");
    }
    mudskipper_blackbox::set_meta("amd.replacement.6d7f", &line);
    let (w, w2) = HEAP_MERGE_WATERFALLS;
    super::event(
        EV_HEAP_MERGE_6D7F,
        why.code(),
        [
            hash_word(program),
            u64::from(why == HeapMerge::Taken),
            u64::from(wide),
            mudskipper_blackbox::payload::pack_u32x2(u64::from(w), u64::from(w2)),
        ],
    );
}

#[cfg(test)]
mod heap_merge_tests {
    use super::*;

    fn source() -> String {
        std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../shaders/replace/6d7fe7745ab9c6d8.compute.hlsl"),
        )
        .unwrap()
    }

    #[test]
    fn heap_merge_is_amd_only_and_off_by_default() {
        // Another card: never on, and the variable is not even read.
        assert!(!heap_merge_6d7f_for(false, || panic!("not read off AMD")));
        assert!(!heap_merge_6d7f_for(true, || false));
        assert!(heap_merge_6d7f_for(true, || true));
        // As a test card that is not AMD's, the cached switch says off whatever is set.
        super::super::test_card(false, || assert!(!super::super::switch(HEAP_MERGE_6D7F)));
        assert!(super::super::plan_code(EV_HEAP_MERGE_6D7F) && (772..=779).contains(&EV_HEAP_MERGE_6D7F));
        let codes: Vec<u16> = [HeapMerge::Taken, HeapMerge::NoBuild, HeapMerge::Bindings, HeapMerge::NoReplacement, HeapMerge::RegsOn]
            .map(HeapMerge::code)
            .to_vec();
        assert_eq!(codes, [1, 2, 3, 4, 5]);
    }

    #[test]
    fn heap_merge_line_is_the_plan_s() {
        assert_eq!(
            heap_merge_line(HeapMerge::Taken, true),
            "6d7f heap merge: on, waterfalls 101 -> 21 (RGA gfx1100; amd-heap-6d7f, both heaps)"
        );
        assert!(heap_merge_line(HeapMerge::RegsOn, false).starts_with("6d7f heap merge: asked, not used (RegsOn)"));
    }

    // The default build (NVIDIA's and every card's without the switch) compiles the old lines: each
    // region is `#ifdef` (the merge) / `#else` (the old lines, the compiler's waterfalls) / `#endif`,
    // none nested, and the old lines hold no wave read; the merged part reads its view only through
    // the wave's index. (dxc on the edited file without the define gives the old file's bytes, both
    // heaps and with CMAC_AMD_REGS_6D7F or CMAC_RT_COUNTS, measured 2026-12-26; the app's test
    // `the_build_writes_6d7f_s_heap_merge_builds_beside_its_own` checks the build's outputs.)
    #[test]
    fn heap_merge_regions_keep_the_old_lines_as_the_default() {
        let text = source();
        let open = format!("#ifdef {HEAP_MERGE_6D7F}");
        let (mut regions, mut state) = (0, 0);
        let (mut merged, mut old) = (String::new(), String::new());
        for line in text.lines() {
            match (state, line) {
                (0, l) if l == open => {
                    state = 1;
                    regions += 1;
                    merged.clear();
                    old.clear();
                }
                (1, "#else") => state = 2,
                (2, "#endif") => {
                    assert_eq!(merged.matches("WaveReadLaneFirst(").count(), 1, "region {regions}");
                    assert_eq!(merged.matches("break;").count(), 1, "region {regions}");
                    assert!(!merged.contains("NonUniformResourceIndex"), "region {regions}");
                    assert!(old.contains("NonUniformResourceIndex"), "region {regions}");
                    assert!(!old.contains("WaveReadLaneFirst") && !old.contains("break;"), "region {regions}");
                    state = 0;
                }
                (1 | 2, l) => {
                    assert!(!l.trim_start().starts_with('#'), "nested directive in region {regions}: {l}");
                    let part = if state == 1 { &mut merged } else { &mut old };
                    part.push_str(l);
                    part.push('\n');
                }
                _ => {}
            }
        }
        assert_eq!(state, 0);
        assert_eq!(regions, 21);
        // Outside the regions no lane-indexed view read is left for the define to merge.
        let outside: usize = {
            let mut n = 0;
            let mut inside = false;
            for l in text.lines() {
                if l == open {
                    inside = true;
                } else if l == "#endif" && inside {
                    inside = false;
                } else if !inside && !l.trim_start().starts_with("//") {
                    n += l.matches("NonUniformResourceIndex").count();
                }
            }
            n
        };
        assert_eq!(outside, 0);
    }
}
