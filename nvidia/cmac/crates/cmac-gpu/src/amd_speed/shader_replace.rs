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

/// p05-s3 (2026-12-26): `CMAC_AMD_P05S3_TWIN`, the bit-for-bit twin of 39f0's hand build against
/// its translation on live inputs (B3's shadow check reused; diagnostic only, off by default).
pub mod p05s3_twin;

/// Translator plan phase 3 (2026-12-28): `CMAC_AMD_HAND`, the generic AMD-only hand programs
/// (`shaders/amd-hand/`), off by default.
pub mod hand;

/// Translator plan phase 3 (2026-12-28): `CMAC_AMD_HAND_TWIN`, the p05-s3 twin made general for a
/// compute hand program of `shaders/amd-hand/` (diagnostic only, off by default).
pub mod hand_twin;

/// p08-a1: the multi-record mesh `ExecuteIndirect` micro-test (test code only, never in the exe;
/// `#[ignore]`, run by hand on an AMD card). It gates p08-s7 (`CMAC_AMD_EI_MERGE`).
#[cfg(test)]
mod ei_micro;

/// o66 C4 (T03-P1): the d16 probe for 59b1, native half texture returns against today's f32
/// sample + narrowing, bit by bit (test code only, never in the exe; `#[ignore]`, by hand on an
/// AMD card). It gates the native d16 form.
#[cfg(test)]
mod d16_probe;

/// Translator plan phase 3 N1: the native narrowing probe, the card's f32 -> f16 conversions
/// against the translator's exact narrowing over every f32 (test code only, never in the exe;
/// `#[ignore]`, by hand on an AMD card). It gates `CMAC_AMD_XR3_NATIVE_NARROW`.
#[cfg(test)]
mod narrow_probe;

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

// ---------------------------------------------------------------------------------------------
// p09-g1-a (gate-a3-a3-2809): `CMAC_AMD_RAYBIN_SCAN`, a replacement of 2809db6c31de483d
// (CS_GenerateRayBinOffsets), which has none in `shaders/replace`. Its source
// (`shaders/amd-raybin/2809db6c31de483d.compute.hlsl`) is built only into
// `target/shader-replace/amd-raybin/` and its `heap-2097152/` (`apps/cmac/build.rs`), which
// `crate::shader_replace::take_amd_raybin` reads only on an AMD card with the switch on. The same
// values at the same indices: the 8 counts loaded at once, one atomic of the 8 types' sum in place of
// 8 in type order (one wave, alone in its barrier group), the bases from prefix sums, and the list
// stores flattened over 256 threads; the translation's guard of 4,096 store passes kept. Off by
// default; never read on another card, so an NVIDIA run's files and identity are as before.
// ---------------------------------------------------------------------------------------------

/// The switch (an on word: `1`, `on`, `true`, `yes`).
pub const RAYBIN_SCAN: &str = "CMAC_AMD_RAYBIN_SCAN";

/// The program it replaces (lower-case hash, as the replacements' folder names it).
pub const RAYBIN_PROGRAM: &str = "2809db6c31de483d";

/// The replacement's group: one group a console group, 256 threads (4 waves of 64).
pub const RAYBIN_THREADS: u32 = 256;

/// Black-box code: the switch read on an AMD card with it set (once, when the replacement folder
/// is read). aux = [`RayBin::code`]; p0 = the program's hash; p1 = taken (0/1); p2 = its wide
/// heap's build taken too (0/1); p3 = `pack_u32x2(groups, threads)` (1, [`RAYBIN_THREADS`]).
pub const EV_RAYBIN_SCAN: u16 = 777;

/// What became of the build (event 777's aux).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RayBin {
    /// The build (both heaps) is the program's replacement now.
    Taken,
    /// No build in `amd-raybin/`, or none in its `heap-2097152/` (one without its wide build would
    /// hold the whole run to the 1,000,000-slot heap, so it is not taken).
    NoBuild,
    /// The build does not load (named or made wrong; the log says why).
    Refused,
    /// The folder already has a replacement for the program: it stays.
    HasReplacement,
}

impl RayBin {
    pub const fn code(self) -> u16 {
        match self {
            Self::Taken => 1,
            Self::NoBuild => 2,
            Self::Refused => 3,
            Self::HasReplacement => 4,
        }
    }
}

/// Whether the parallel ray-bin scan is wanted, the card and the switch given; the switch is read
/// only on an AMD card (pure, for the tests).
pub fn raybin_scan_for(amd: bool, asked: impl FnOnce() -> bool) -> bool {
    amd && asked()
}

/// Whether this run takes 2809's parallel scan: `CMAC_AMD_RAYBIN_SCAN` on an AMD card. Off by
/// default; on any other card the variable is not read. Read once, so the folder's identity and
/// the files agree.
pub fn raybin_scan() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| raybin_scan_for(super::amd(), || super::switch(RAYBIN_SCAN)))
}

/// The log line the plan row names (`amd.replacement` + "ray-bin offsets: parallel scan on, groups G").
pub fn raybin_line(why: RayBin, wide: bool) -> String {
    match why {
        RayBin::Taken => format!(
            "ray-bin offsets: parallel scan on, groups 1 of {RAYBIN_THREADS} threads (2809; amd-raybin{})",
            if wide { ", both heaps" } else { "" }
        ),
        why => format!("ray-bin offsets: parallel scan asked, not used ({why:?}); the translation runs"),
    }
}

/// Says what became of the build: once in the log, as the black box's meta
/// `amd.replacement.2809` (its own key, so the other items' lines stay) and as event 777. Called by
/// `crate::shader_replace` only when [`raybin_scan`] is on.
pub fn note_raybin(why: RayBin, wide: bool) {
    let line = raybin_line(why, wide);
    if why == RayBin::Taken {
        tracing::info!(program = RAYBIN_PROGRAM, wide, "{line} ({RAYBIN_SCAN}, AMD only; the same values at the same indices)");
    } else {
        tracing::warn!(program = RAYBIN_PROGRAM, ?why, "{line} ({RAYBIN_SCAN}, AMD only)");
    }
    mudskipper_blackbox::set_meta("amd.replacement.2809", &line);
    super::event(
        EV_RAYBIN_SCAN,
        why.code(),
        [
            hash_word(RAYBIN_PROGRAM),
            u64::from(why == RayBin::Taken),
            u64::from(wide),
            mudskipper_blackbox::payload::pack_u32x2(1, u64::from(RAYBIN_THREADS)),
        ],
    );
}

// ---------------------------------------------------------------------------------------------
// The next plan's onewave-4 (2026-12-27, N2 area 5): `CMAC_AMD_RAYBIN_9D1D`, a sub-switch of
// `CMAC_AMD_RAYBIN_SCAN` (on only with it), a replacement of 9d1d228b02e56a96 (the second
// CS_GenerateRayBinOffsets: the same body as 2809's, other inputs) in the light one-wave form: 64
// threads, no group memory, the 8 counts loaded at once, ONE atomic of the 8 types' sum, then the
// console's per-type offsets and per-lane store loops. Its source
// (`shaders/amd-raybin/9d1d228b02e56a96.compute.hlsl`) is built beside 2809's, read only by
// `crate::shader_replace::take_amd_raybin_9d1d` on an AMD card with both switches on. Off by
// default; never read on another card. No black-box event of its own (the plan's spares are given
// out): its line and the meta `amd.replacement.9d1d`.
// ---------------------------------------------------------------------------------------------

/// The sub-switch (an on word: `1`, `on`, `true`, `yes`); taken only while [`RAYBIN_SCAN`] is on.
pub const RAYBIN_9D1D: &str = "CMAC_AMD_RAYBIN_9D1D";

/// The program it replaces (lower-case hash, as the replacements' folder names it).
pub const RAYBIN_9D1D_PROGRAM: &str = "9d1d228b02e56a96";

/// The replacement's group: one wave of 64 (the light form; not 2809's 256 threads).
pub const RAYBIN_9D1D_THREADS: u32 = 64;

/// Whether 9d1d's light form is wanted: an AMD card, 2809's scan on, and its own switch asked (read
/// only when the first two hold). Pure, for the tests.
pub fn raybin_9d1d_for(amd: bool, scan: bool, asked: impl FnOnce() -> bool) -> bool {
    amd && scan && asked()
}

/// Whether this run takes 9d1d's light form: `CMAC_AMD_RAYBIN_9D1D` with `CMAC_AMD_RAYBIN_SCAN` on
/// an AMD card. On by default on an AMD card since 2026-12-27 (the AMD defaults table; `=0` turns it
/// off). Read once, so the folder's identity and the files agree.
pub fn raybin_9d1d() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| raybin_9d1d_for(super::amd(), raybin_scan(), || super::switch(RAYBIN_9D1D)))
}

/// Its log line and meta value.
pub fn raybin_9d1d_line(why: RayBin, wide: bool) -> String {
    match why {
        RayBin::Taken => format!(
            "ray-bin offsets 9d1d: light one-wave form on, groups 1 of {RAYBIN_9D1D_THREADS} threads, one atomic (onewave-4; amd-raybin{})",
            if wide { ", both heaps" } else { "" }
        ),
        why => format!("ray-bin offsets 9d1d: light one-wave form asked, not used ({why:?}); the translation runs"),
    }
}

/// Says what became of 9d1d's build: once in the log and as the black box's meta
/// `amd.replacement.9d1d` (no event: the plan's spare codes are all given out). Called by
/// `crate::shader_replace` only when [`raybin_9d1d`] is on.
pub fn note_raybin_9d1d(why: RayBin, wide: bool) {
    let line = raybin_9d1d_line(why, wide);
    if why == RayBin::Taken {
        tracing::info!(program = RAYBIN_9D1D_PROGRAM, wide, "{line} ({RAYBIN_9D1D}, AMD only; the same values at the same indices)");
    } else {
        tracing::warn!(program = RAYBIN_9D1D_PROGRAM, ?why, "{line} ({RAYBIN_9D1D}, AMD only)");
    }
    super::meta("amd.replacement.9d1d", &line);
}

/// A model of the program on the host, for the tests: the translation's walk (one lane at a time
/// per type, in wave order) and the replacement's (`shaders/amd-raybin/...`), written from the two
/// listings. Each returns the written list and offsets slots and the counter's end value.
#[cfg(test)]
mod raybin_model {
    pub const MAX_ELEMENT: u32 = 134_217_727;
    pub const PASS_CAP: u32 = 4096;

    /// One dispatch's inputs: 64 lanes' 8 counts, the active lane count (x * y), the stride, the
    /// counter before it, the group.
    pub struct Input {
        pub counts: Vec<u32>,
        pub active: u32,
        pub stride: u32,
        pub counter: u32,
        pub group: u32,
    }

    pub type Writes = std::collections::BTreeMap<u32, u32>;

    fn value(k: u32, run: u32, high: u32, n: u32, chunks: u32) -> u32 {
        (((k << 5).wrapping_add(run).wrapping_add(high)) & 0x07FF_FFFF) | if k == chunks.wrapping_sub(1) { n << 27 } else { 0 }
    }

    fn count(input: &Input, lane: u32, t: u32) -> u32 {
        input.counts[(lane * 8 + t) as usize]
    }

    /// The translation: per type, the alive lanes store their offset; those with n != 0 add their
    /// chunks through one atomic of the wave's sum (first return + exclusive prefix); then each runs
    /// its store loop and ends after the 4,096th pass.
    pub fn serial(input: &Input) -> (Writes, Writes, u32) {
        serial_with(input, high_2809)
    }

    /// 2809's high term: `(i * S) << 15`.
    pub fn high_2809(i: u32, stride: u32) -> u32 {
        i.wrapping_mul(stride) << 15
    }

    /// 9d1d's high term (onewave-4): `i * S * S`.
    pub fn high_9d1d(i: u32, stride: u32) -> u32 {
        i.wrapping_mul(stride).wrapping_mul(stride)
    }

    /// The translation's walk with the program's high term (`high_of(i, S)`).
    pub fn serial_with(input: &Input, high_of: fn(u32, u32) -> u32) -> (Writes, Writes, u32) {
        let (mut list, mut offsets, mut counter) = (Writes::new(), Writes::new(), input.counter);
        let lane_i = |lane: u32| (input.group << 6).wrapping_add(lane);
        let mut alive: Vec<bool> = (0..64).map(|l| input.active > lane_i(l)).collect();
        let mut run = [0u32; 64];
        for t in 0..8 {
            for lane in 0..64 {
                if alive[lane as usize] {
                    offsets.insert(lane_i(lane).wrapping_shl(3).wrapping_add(t).min(MAX_ELEMENT), run[lane as usize]);
                }
            }
            let part: Vec<u32> = (0..64).filter(|&l| alive[l as usize] && count(input, l, t) != 0).collect();
            if part.is_empty() {
                continue;
            }
            let chunks = |l: u32| count(input, l, t).wrapping_add(31) >> 5;
            let sum = part.iter().fold(0u32, |a, &l| a.wrapping_add(chunks(l)));
            let first = counter;
            counter = counter.wrapping_add(sum);
            let mut prefix = 0u32;
            for &l in &part {
                let (n, c, i) = (count(input, l, t), chunks(l), lane_i(l));
                let base = first.wrapping_add(prefix);
                prefix = prefix.wrapping_add(c);
                let high = high_of(i, input.stride);
                let mut ended = false;
                let mut k = 0u32;
                let mut passes = 0u32;
                while k < c {
                    list.insert(base.wrapping_add(k).min(MAX_ELEMENT), value(k, run[l as usize], high, n, c));
                    k += 1;
                    if k == c {
                        break;
                    }
                    passes += 1;
                    if passes >= PASS_CAP {
                        ended = true;
                        break;
                    }
                }
                if ended {
                    alive[l as usize] = false;
                } else {
                    run[l as usize] = run[l as usize].wrapping_add(n);
                }
            }
            // Lanes with n == 0 add it (0) to their run, as the translation's join does.
        }
        (list, offsets, counter)
    }

    /// The replacement: the first wave's lanes, then one atomic, then the flat store pass over
    /// 256 threads with the segment search.
    pub fn parallel(input: &Input) -> (Writes, Writes, u32) {
        let (mut list, mut offsets, mut counter) = (Writes::new(), Writes::new(), input.counter);
        let mut chunks = [[0u32; 64]; 8];
        let mut stores = [[0u32; 64]; 8];
        let mut run_at = [[0u32; 64]; 8];
        let mut high = [0u32; 64];
        let mut any = false;
        for lane in 0..64u32 {
            let i = (input.group << 6).wrapping_add(lane);
            let active = input.active > i;
            if active {
                high[lane as usize] = i.wrapping_mul(input.stride) << 15;
            }
            let (mut alive, mut run) = (active, 0u32);
            for t in 0..8u32 {
                let n = if active { count(input, lane, t) } else { 0 };
                run_at[t as usize][lane as usize] = run;
                if alive {
                    offsets.insert(i.wrapping_shl(3).wrapping_add(t).min(MAX_ELEMENT), run);
                }
                let part = alive && n != 0;
                any |= part;
                let c = n.wrapping_add(31) >> 5;
                chunks[t as usize][lane as usize] = if part { c } else { 0 };
                stores[t as usize][lane as usize] = if part { c.min(PASS_CAP) } else { 0 };
                if part && c > PASS_CAP {
                    alive = false;
                } else if alive {
                    run = run.wrapping_add(n);
                }
            }
        }
        let sums: Vec<u32> = chunks.iter().map(|t| t.iter().fold(0u32, |a, &c| a.wrapping_add(c))).collect();
        let grand = sums.iter().fold(0u32, |a, &s| a.wrapping_add(s));
        let first = counter;
        if any {
            counter = counter.wrapping_add(grand);
        }
        let mut seg_start = vec![0u32; 512];
        let mut seg_base = vec![0u32; 512];
        let (mut type_base, mut start) = (first, 0u32);
        for t in 0..8 {
            let (mut p, mut q) = (0u32, 0u32);
            for lane in 0..64 {
                let seg = t * 64 + lane;
                seg_start[seg] = start + q;
                seg_base[seg] = type_base.wrapping_add(p);
                p = p.wrapping_add(chunks[t][lane]);
                q += stores[t][lane];
            }
            type_base = type_base.wrapping_add(sums[t]);
            start += q;
        }
        let total = start;
        for thread in 0..256u32 {
            let mut s = thread;
            while s < total {
                let mut at = 0usize;
                let mut step = 256usize;
                while step != 0 {
                    if seg_start[at + step] <= s {
                        at += step;
                    }
                    step >>= 1;
                }
                let (t, lane) = (at / 64, at % 64);
                let k = s - seg_start[at];
                let n = if (input.group << 6).wrapping_add(lane as u32) < input.active { count(input, lane as u32, t as u32) } else { 0 };
                let c = n.wrapping_add(31) >> 5;
                let at_index = seg_base[at].wrapping_add(k).min(MAX_ELEMENT);
                assert!(list.insert(at_index, value(k, run_at[t][lane], high[lane], n, c)).is_none(), "slot {at_index} twice");
                s += 256;
            }
        }
        (list, offsets, counter)
    }

    /// onewave-4: 9d1d's light one-wave replacement (`shaders/amd-raybin/9d1d...`): each lane's walk
    /// from its counts alone, ONE atomic of the 8 types' wave sums, then type by type every lane's
    /// offset and every lane's store loop (min(c, 4,096) stores), as the console orders them.
    pub fn light_9d1d(input: &Input) -> (Writes, Writes, u32) {
        let (mut list, mut offsets, mut counter) = (Writes::new(), Writes::new(), input.counter);
        let mut alive_at = [[false; 64]; 8];
        let mut run_at = [[0u32; 64]; 8];
        let mut chunks = [[0u32; 64]; 8];
        let mut stores = [[0u32; 64]; 8];
        let mut n_at = [[0u32; 64]; 8];
        let mut high = [0u32; 64];
        let mut any = false;
        for lane in 0..64u32 {
            let i = (input.group << 6).wrapping_add(lane);
            let active = input.active > i;
            if active {
                high[lane as usize] = high_9d1d(i, input.stride);
            }
            let (mut alive, mut run) = (active, 0u32);
            for t in 0..8usize {
                let n = if active { count(input, lane, t as u32) } else { 0 };
                let l = lane as usize;
                n_at[t][l] = n;
                alive_at[t][l] = alive;
                run_at[t][l] = run;
                let part = alive && n != 0;
                any |= part;
                let c = n.wrapping_add(31) >> 5;
                chunks[t][l] = if part { c } else { 0 };
                stores[t][l] = if part { c.min(PASS_CAP) } else { 0 };
                if part && c > PASS_CAP {
                    alive = false;
                } else if alive {
                    run = run.wrapping_add(n);
                }
            }
        }
        let sums: Vec<u32> = chunks.iter().map(|t| t.iter().fold(0u32, |a, &c| a.wrapping_add(c))).collect();
        let grand = sums.iter().fold(0u32, |a, &s| a.wrapping_add(s));
        let first = counter;
        if any {
            counter = counter.wrapping_add(grand);
        }
        let mut type_base = first;
        for t in 0..8usize {
            for lane in 0..64usize {
                let i = (input.group << 6).wrapping_add(lane as u32);
                if alive_at[t][lane] {
                    offsets.insert(i.wrapping_shl(3).wrapping_add(t as u32).min(MAX_ELEMENT), run_at[t][lane]);
                }
            }
            let mut prefix = 0u32;
            for lane in 0..64usize {
                let base = type_base.wrapping_add(prefix);
                prefix = prefix.wrapping_add(chunks[t][lane]);
                let (n, c) = (n_at[t][lane], chunks[t][lane]);
                for k in 0..stores[t][lane] {
                    list.insert(base.wrapping_add(k).min(MAX_ELEMENT), value(k, run_at[t][lane], high[lane], n, c));
                }
            }
            type_base = type_base.wrapping_add(sums[t]);
        }
        (list, offsets, counter)
    }
}

#[cfg(test)]
mod raybin_tests {
    use super::raybin_model::{Input, parallel, serial};
    use super::*;

    fn source() -> String {
        std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../shaders/amd-raybin/2809db6c31de483d.compute.hlsl"),
        )
        .unwrap()
    }

    #[test]
    fn raybin_scan_is_amd_only_and_off_by_default() {
        // Another card: never on, and the variable is not even read.
        assert!(!raybin_scan_for(false, || panic!("not read off AMD")));
        assert!(!raybin_scan_for(true, || false));
        assert!(raybin_scan_for(true, || true));
        super::super::test_card(false, || assert!(!super::super::switch(RAYBIN_SCAN)));
        // Unset it is in the AMD defaults table (2026-12-27): on exactly where the card is AMD's.
        if std::env::var_os(RAYBIN_SCAN).is_none() {
            assert_eq!(raybin_scan(), super::super::amd());
        }
        assert!(super::super::plan_code(EV_RAYBIN_SCAN) && (772..=779).contains(&EV_RAYBIN_SCAN));
        let codes = [RayBin::Taken, RayBin::NoBuild, RayBin::Refused, RayBin::HasReplacement].map(RayBin::code);
        assert_eq!(codes, [1, 2, 3, 4]);
        // Its own code, not one of the lane's earlier items'.
        assert!(![EV_RT_REPLACE_ONLY, EV_RT_REPLACE_TAKEN, EV_HEAP_MERGE_6D7F, 775, 776].contains(&EV_RAYBIN_SCAN));
    }

    #[test]
    fn raybin_line_is_the_plan_s() {
        assert_eq!(
            raybin_line(RayBin::Taken, true),
            "ray-bin offsets: parallel scan on, groups 1 of 256 threads (2809; amd-raybin, both heaps)"
        );
        assert!(raybin_line(RayBin::NoBuild, false).starts_with("ray-bin offsets: parallel scan asked, not used (NoBuild)"));
    }

    // The source keeps the translation's bounds and guard and its group size is the model's.
    #[test]
    fn raybin_source_keeps_the_translation_s_bounds_and_guard() {
        let text = source();
        for needle in [
            "static const uint PASS_CAP = 4096u;",
            "static const uint MAX_ELEMENT = 134217727u;",
            "[WaveSize(64)]",
            "[numthreads(256, 1, 1)]",
            "e & 0xCFFFFFFFu",
            "(ae >> 26u) & 12u",
            "constants.Load4(cb + 144u)",
            "constants.Load4(cb + 496u).y",
            "& 0x07FFFFFFu",
            "#include \"../replace/view_heap_layout.hlsli\"",
        ] {
            assert!(text.contains(needle), "{needle}");
        }
        assert_eq!(text.matches("InterlockedAdd(").count(), 1);
        assert_eq!(RAYBIN_THREADS, 256);
        assert!(!text.contains("[RootSignature"));
    }

    fn source_9d1d() -> String {
        std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../shaders/amd-raybin/9d1d228b02e56a96.compute.hlsl"),
        )
        .unwrap()
    }

    // onewave-4: AMD only, only with 2809's scan on; never read off AMD. On by default on an AMD card
    // since 2026-12-27 (C10 + the final check's pictures, the user's look).
    #[test]
    fn raybin_9d1d_needs_the_scan_and_its_own_switch() {
        assert!(!raybin_9d1d_for(false, true, || panic!("not read off AMD")));
        assert!(!raybin_9d1d_for(true, false, || panic!("not read without the scan")));
        assert!(!raybin_9d1d_for(true, true, || false));
        assert!(raybin_9d1d_for(true, true, || true));
        assert!(super::super::AMD_DEFAULT_ON.contains(&RAYBIN_9D1D), "on by default on an AMD card");
        super::super::test_card(false, || assert!(!super::super::switch(RAYBIN_9D1D)));
        super::super::test_card(true, || assert!(super::super::switch(RAYBIN_9D1D)));
        assert_ne!(RAYBIN_9D1D_PROGRAM, RAYBIN_PROGRAM);
        assert!(raybin_9d1d_line(RayBin::Taken, true).ends_with("(onewave-4; amd-raybin, both heaps)"));
        assert!(raybin_9d1d_line(RayBin::Refused, false).contains("not used (Refused)"));
    }

    // The light form's source: one wave of 64, no group memory or barrier, one atomic, the
    // translation's bounds and guard, and 9d1d's own inputs (12 user-data dwords).
    #[test]
    fn raybin_9d1d_source_is_the_light_form_with_9d1d_s_inputs() {
        let text = source_9d1d();
        for needle in [
            "static const uint PASS_CAP = 4096u;",
            "static const uint MAX_ELEMENT = 134217727u;",
            "static const uint BOUND_CAP = 0x7FFFFFC0u;",
            "[WaveSize(64)]",
            "[numthreads(64, 1, 1)]",
            "uint4 ud[3];",
            "table_entry(ud[1].x, 4128u)",
            "((ud[1].z + 49u) << 4u) | 8u",
            "group.x + ud[2].z",
            "constants.Load4(cb + 176u).y",
            "i * stride * stride",
            "table_entry(views, 0u)",
            "table_entry(views, 32u)",
            "table_entry(views, 64u)",
            "table_entry(views, 96u)",
            "e & 0xCFFFFFFFu",
            "(ae >> 26u) & 12u",
            "& 0x07FFFFFFu",
            "#include \"../replace/view_heap_layout.hlsli\"",
        ] {
            assert!(text.contains(needle), "{needle}");
        }
        assert_eq!(text.matches("InterlockedAdd(").count(), 1);
        assert!(!text.contains("groupshared") && !text.contains("GroupMemoryBarrier"));
        assert!(!text.contains("[RootSignature"));
        assert_eq!(RAYBIN_9D1D_THREADS, 64);
    }

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 16) as u32
        }
    }

    fn check(input: &Input) {
        let (l1, o1, c1) = serial(input);
        let (l2, o2, c2) = parallel(input);
        assert_eq!(c1, c2, "counter");
        assert_eq!(o1, o2, "offsets");
        assert_eq!(l1, l2, "list");
    }

    // onewave-4: 9d1d's light form writes what 9d1d's translation does, slot for slot, and leaves
    // the same counter: random counts, inactive lanes, lanes past the guard, n near 2^32, later groups.
    #[test]
    fn raybin_9d1d_light_form_matches_the_translation() {
        use super::raybin_model::{high_9d1d, light_9d1d, serial_with};
        let mut rng = Rng(0x9d1d_228b_02e5_6a96);
        let check = |input: &Input| {
            let (l1, o1, c1) = serial_with(input, high_9d1d);
            let (l2, o2, c2) = light_9d1d(input);
            assert_eq!(c1, c2, "counter");
            assert_eq!(o1, o2, "offsets");
            assert_eq!(l1, l2, "list");
        };
        for case in 0..400u32 {
            let mut counts = vec![0u32; 512];
            for c in counts.iter_mut() {
                *c = match rng.next() % 8 {
                    0..=3 => 0,
                    4 | 5 => rng.next() % 64,
                    6 => rng.next() % 4000,
                    _ => rng.next() % 40_000,
                };
            }
            if case % 5 == 0 {
                counts[(rng.next() % 512) as usize] = 4097 * 32 + rng.next() % 100_000;
            }
            if case % 37 == 0 {
                counts[(rng.next() % 512) as usize] = u32::MAX - rng.next() % 31;
            }
            check(&Input {
                counts,
                active: if case % 3 == 0 { rng.next() % 70 } else { 64 + rng.next() % 200 },
                stride: rng.next() % 100_000,
                counter: rng.next(),
                group: case % 4,
            });
        }
        let zero = Input { counts: vec![0; 512], active: 64, stride: 7, counter: 99, group: 0 };
        let (list, offsets, counter) = light_9d1d(&zero);
        assert!(list.is_empty() && offsets.len() == 512 && counter == 99);
        check(&zero);
        // 9d1d's high term is i * S * S, not 2809's (i * S) << 15.
        assert_eq!(high_9d1d(3, 5), 75);
        assert_ne!(high_9d1d(3, 5), super::raybin_model::high_2809(3, 5));
    }

    // The replacement's walk writes what the translation's does, slot for slot, and leaves the
    // same counter: random counts, sparse and dense, inactive lanes, lanes past the guard.
    #[test]
    fn raybin_parallel_scan_matches_the_translation() {
        let mut rng = Rng(0x2809_db6c_31de_483d);
        for case in 0..400 {
            let mut counts = vec![0u32; 512];
            for c in counts.iter_mut() {
                *c = match rng.next() % 8 {
                    0..=3 => 0,
                    4 | 5 => rng.next() % 64,
                    6 => rng.next() % 4000,
                    _ => rng.next() % 40_000,
                };
            }
            // Some lanes past the guard (more than 4,096 chunks in one type), and an n near 2^32.
            if case % 5 == 0 {
                counts[(rng.next() % 512) as usize] = 4097 * 32 + rng.next() % 100_000;
            }
            if case % 37 == 0 {
                counts[(rng.next() % 512) as usize] = u32::MAX - rng.next() % 31;
            }
            let input = Input {
                counts,
                active: if case % 3 == 0 { rng.next() % 70 } else { 64 },
                stride: rng.next() % 1000,
                counter: rng.next() % 1_000_000,
                group: 0,
            };
            check(&input);
        }
        // Nothing to write: no atomic, no list store, the counter as it was.
        let zero = Input { counts: vec![0; 512], active: 64, stride: 7, counter: 99, group: 0 };
        let (list, offsets, counter) = parallel(&zero);
        assert!(list.is_empty());
        assert_eq!(offsets.len(), 512);
        assert_eq!(counter, 99);
        check(&zero);
        // A later group: its lanes are 64 g + lane.
        let mut counts = vec![0u32; 512];
        for (j, c) in counts.iter_mut().enumerate() {
            *c = (j as u32 * 37) % 300;
        }
        check(&Input { counts, active: 100, stride: 3, counter: 5, group: 1 });
    }
}

// ---------------------------------------------------------------------------------------------
// p05-s3 (research/speed-plan/p05-s3/FINAL-DESIGN.md): `CMAC_AMD_39F0_HAND`, a hand-written program
// for 39f0e9aeb156a61c (the big ray program), which has no replacement in `shaders/replace`. Its
// source (`shaders/amd-39f0/39f0e9aeb156a61c.compute.hlsl` and its `.hlsli` parts) is built only
// into `target/shader-replace/amd-39f0/` and its `heap-2097152/` (`apps/cmac/build.rs`), which
// `crate::shader_replace::take_amd_39f0` reads only on an AMD card with the switch on. It keeps every
// float, DXIL and wave operation of the translation in the same data order; what changes is the
// shape: the two occupancy trees become one test of the 8 corners, the lane-clear loop three stores,
// the group's count is read again after the main loop instead of carried, views are made at their
// use, and only the table words and root constants (never a data view) are read again at their use.
// Off by default; never read on another card, so an NVIDIA run's files and identity are as before.
// One change at a time: it stands aside while a translator route for the same program is on.
// ---------------------------------------------------------------------------------------------

/// The switch (an on word: `1`, `on`, `true`, `yes`).
pub const HAND_39F0: &str = "CMAC_AMD_39F0_HAND";

/// The program it replaces (lower-case hash, as the replacements' folder names it).
pub const HAND_39F0_PROGRAM: &str = "39f0e9aeb156a61c";

/// RGA gfx1100 on the shipped build (both heaps): (VGPRs, scratch bytes), for the log line and
/// event 778's p3. From the p05-s3 RGA gate (RGA 2.15.1 on the frozen source after the FMad
/// unmark step and the NaN-exact compares, 2026-12-27): 96 VGPRs, 0 bytes of scratch, 96 SGPRs,
/// 8,530 instructions. `hand_39f0_rga_is_the_gate_s_pass`
/// fails on (0, 0) or on numbers outside the gate.
pub const HAND_39F0_RGA: (u32, u32) = (96, 0);

/// The translation's, on the same gate (2026-12-26 base run): 256 VGPRs, 3,344 bytes of scratch.
pub const HAND_39F0_TRANSLATION_RGA: (u32, u32) = (256, 3344);

/// Black-box code: the switch read on an AMD card with it set (once, when the replacement folder
/// is read). aux = [`Hand39f0::code`]; p0 = the program's hash; p1 = taken (0/1); p2 = its wide
/// heap's build taken too (0/1); p3 = `pack_u32x2(VGPRs, scratch bytes)`, [`HAND_39F0_RGA`].
pub const EV_HAND_39F0: u16 = 778;

/// The translator routes for 39f0 it stands aside for, by switch: p02-g2's first-lane loop bound,
/// and the name the plan gives p02-g1's copy removal (not built in this tree; when it is, its own
/// constant takes this place). p02-a4 has no switch yet; it joins this list when it has one. The
/// vote fold (`CMAC_VOTE_FOLD`, not a `CMAC_AMD_` switch) is asked by program, in
/// [`hand_39f0_translator_route`].
pub const HAND_39F0_ROUTES: [&str; 2] =
    [cmac_shader::emit::amd_speed::translator_tune::HOIST_BOUND, "CMAC_AMD_39F0_NO_COPY"];

/// What became of the build (event 778's aux).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hand39f0 {
    /// The build (both heaps) is the program's replacement now.
    Taken,
    /// No build in `amd-39f0/`, or none in its `heap-2097152/` (one without its wide build would
    /// hold the whole run to the 1,000,000-slot heap, so it is not taken).
    NoBuild,
    /// The build does not load (named or made wrong; the log says why).
    Refused,
    /// The folder already has a replacement for the program: it stays.
    HasReplacement,
    /// A translator route for 39f0 is on: the translation (with that route) runs, one change at a
    /// time.
    TranslatorRoute,
}

impl Hand39f0 {
    pub const fn code(self) -> u16 {
        match self {
            Self::Taken => 1,
            Self::NoBuild => 2,
            Self::Refused => 3,
            Self::HasReplacement => 4,
            Self::TranslatorRoute => 5,
        }
    }
}

/// Whether the hand program is wanted, the card and the switch given; the switch is read only on
/// an AMD card (pure, for the tests).
pub fn hand_39f0_for(amd: bool, asked: impl FnOnce() -> bool) -> bool {
    amd && asked()
}

/// Whether this run takes 39f0's hand program: `CMAC_AMD_39F0_HAND` on an AMD card. Off by
/// default; on any other card the variable is not read. Read once, so the folder's identity and
/// the files agree.
pub fn hand_39f0() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| hand_39f0_for(super::amd(), || super::switch(HAND_39F0)))
}

/// The first translator route for 39f0 that is on, the switches and the vote fold given: one of
/// [`HAND_39F0_ROUTES`] by `on`, else the vote fold's switch name if it takes the program (pure,
/// for the tests).
pub fn hand_39f0_route_for(
    on: impl Fn(&'static str) -> bool,
    vote_fold: impl FnOnce() -> bool,
) -> Option<&'static str> {
    HAND_39F0_ROUTES
        .into_iter()
        .find(|name| on(name))
        .or_else(|| vote_fold().then_some(cmac_shader::emit::VOTE_FOLD_SWITCH))
}

/// [`hand_39f0_route_for`] for this run. Called only once [`hand_39f0`] is on (an AMD card), so no
/// other card reads these switches here.
pub fn hand_39f0_translator_route() -> Option<&'static str> {
    hand_39f0_route_for(super::switch, || cmac_shader::emit::vote_fold_switch().takes(hash_word(HAND_39F0_PROGRAM)))
}

/// The log line the plan row names (`amd.replacement.39f0` + "39f0 replacement: on, VGPR v, scratch
/// s B").
pub fn hand_39f0_line(why: Hand39f0, wide: bool) -> String {
    let (v, s) = HAND_39F0_RGA;
    match why {
        Hand39f0::Taken => format!(
            "39f0 replacement: on, VGPR {v}, scratch {s} B (RGA gfx1100; amd-39f0{})",
            if wide { ", both heaps" } else { "" }
        ),
        why => format!("39f0 replacement: asked, not used ({why:?}); the translation runs"),
    }
}

/// Says what became of the build: once in the log, as the black box's meta
/// `amd.replacement.39f0` (its own key, so the other items' lines stay) and as event 778. `route`
/// names the translator route it stood aside for ([`Hand39f0::TranslatorRoute`]). Called by
/// `crate::shader_replace` only when [`hand_39f0`] is on.
pub fn note_hand_39f0(why: Hand39f0, wide: bool, route: Option<&str>) {
    let line = match route {
        Some(route) => format!("{} (stands aside for {route})", hand_39f0_line(why, wide)),
        None => hand_39f0_line(why, wide),
    };
    if why == Hand39f0::Taken {
        tracing::info!(program = HAND_39F0_PROGRAM, wide, "{line} ({HAND_39F0}, AMD only; the translation's operations in the same data order)");
    } else {
        tracing::warn!(program = HAND_39F0_PROGRAM, ?why, "{line} ({HAND_39F0}, AMD only)");
    }
    mudskipper_blackbox::set_meta("amd.replacement.39f0", &line);
    let (v, s) = HAND_39F0_RGA;
    super::event(
        EV_HAND_39F0,
        why.code(),
        [
            hash_word(HAND_39F0_PROGRAM),
            u64::from(why == Hand39f0::Taken),
            u64::from(wide),
            mudskipper_blackbox::payload::pack_u32x2(u64::from(v), u64::from(s)),
        ],
    );
}

#[cfg(test)]
mod hand_39f0_tests {
    use super::*;

    /// The hand program's source: its main file and its `.hlsli` parts, each file's text in name
    /// order, joined.
    fn source() -> String {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../shaders/amd-39f0");
        let mut paths: Vec<_> = std::fs::read_dir(&dir)
            .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "hlsl" || x == "hlsli"))
            .collect();
        paths.sort();
        assert!(paths.iter().any(|p| p.file_name().is_some_and(|n| n == "39f0e9aeb156a61c.compute.hlsl")));
        paths.iter().map(|p| std::fs::read_to_string(p).unwrap()).collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn hand_39f0_is_amd_only_and_off_by_default() {
        // Another card: never on, and the variable is not even read.
        assert!(!hand_39f0_for(false, || panic!("not read off AMD")));
        assert!(!hand_39f0_for(true, || false));
        assert!(hand_39f0_for(true, || true));
        super::super::test_card(false, || assert!(!super::super::switch(HAND_39F0)));
        // Unset it is an AMD default (2026-12-27): on exactly where the card is AMD's.
        if std::env::var_os(HAND_39F0).is_none() {
            assert_eq!(hand_39f0(), super::super::amd());
        }
        assert!(HAND_39F0.starts_with(super::super::PREFIX));
        assert!(super::super::plan_code(EV_HAND_39F0) && (772..=779).contains(&EV_HAND_39F0));
        let codes = [Hand39f0::Taken, Hand39f0::NoBuild, Hand39f0::Refused, Hand39f0::HasReplacement, Hand39f0::TranslatorRoute]
            .map(Hand39f0::code);
        assert_eq!(codes, [1, 2, 3, 4, 5]);
        // Its own code, not one of the lane's earlier items'.
        assert!(![EV_RT_REPLACE_ONLY, EV_RT_REPLACE_TAKEN, EV_HEAP_MERGE_6D7F, 775, 776, EV_RAYBIN_SCAN].contains(&EV_HAND_39F0));
        assert_eq!(hash_word(HAND_39F0_PROGRAM), cmac_shader::emit::amd_speed::translator_tune::BOUND_PROGRAM);
    }

    #[test]
    fn hand_39f0_stands_aside_for_a_translator_route() {
        assert_eq!(hand_39f0_route_for(|_| false, || false), None);
        assert_eq!(
            hand_39f0_route_for(|n| n == "CMAC_AMD_39F0_HOIST_BOUND", || true),
            Some("CMAC_AMD_39F0_HOIST_BOUND")
        );
        assert_eq!(hand_39f0_route_for(|n| n == "CMAC_AMD_39F0_NO_COPY", || false), Some("CMAC_AMD_39F0_NO_COPY"));
        assert_eq!(hand_39f0_route_for(|_| false, || true), Some("CMAC_VOTE_FOLD"));
        for name in HAND_39F0_ROUTES {
            assert!(name.starts_with(super::super::PREFIX) && name.contains("39F0"), "{name}");
        }
        // The vote fold is asked for this program by its hash: a list without it leaves it alone.
        assert!(!cmac_shader::emit::parse_vote_fold(Some("0873f80dd84a3c5c")).takes(hash_word(HAND_39F0_PROGRAM)));
        assert!(cmac_shader::emit::parse_vote_fold(Some(HAND_39F0_PROGRAM)).takes(hash_word(HAND_39F0_PROGRAM)));
    }

    #[test]
    fn hand_39f0_line_is_the_plan_s() {
        let (v, s) = HAND_39F0_RGA;
        assert_eq!(
            hand_39f0_line(Hand39f0::Taken, true),
            format!("39f0 replacement: on, VGPR {v}, scratch {s} B (RGA gfx1100; amd-39f0, both heaps)")
        );
        assert!(hand_39f0_line(Hand39f0::NoBuild, false).starts_with("39f0 replacement: asked, not used (NoBuild)"));
        assert!(hand_39f0_line(Hand39f0::TranslatorRoute, false).ends_with("; the translation runs"));
    }

    // The gate the build passed (FINAL-DESIGN section 5, step 3): at most 192 VGPRs and at most
    // 1,000 bytes of scratch, both below the translation's. Fails while the constant is unset.
    #[test]
    fn hand_39f0_rga_is_the_gate_s_pass() {
        let (v, s) = HAND_39F0_RGA;
        let (v0, s0) = HAND_39F0_TRANSLATION_RGA;
        assert_ne!(v, 0, "HAND_39F0_RGA is not set from the RGA gate yet");
        assert_eq!((v <= 192, v < v0), (true, true), "{v} VGPRs");
        assert_eq!((s <= 1000, s < s0), (true, true), "{s} B scratch");
    }

    // The source keeps the translation's interface and group and its guards, and its code (line
    // comments left out) has nothing the loader refuses or AMD's compiler faults on, and no
    // built-in half conversion (the translation's rounding is a bit routine). Spaces are left out,
    // so the layout is the writer's.
    #[test]
    fn hand_39f0_source_keeps_the_translation_s_interface_and_guards() {
        let code: String = source().lines().map(|l| l.split("//").next().unwrap_or("")).collect::<Vec<_>>().join("\n");
        let text: String = code.chars().filter(|c| !c.is_whitespace()).collect();
        for needle in [
            "#include\"../replace/view_heap_layout.hlsli\"",
            "register(b0,space0)",
            "uint4ud[2];",
            "ByteAddressBuffertable_lists:register(t252,space1)",
            "groupshareduintlds[128];",
            "[WaveSize(32)]",
            "[numthreads(32,1,1)]",
            "4096",
            "WaveReadLaneFirst(",
            "voidmain(",
        ] {
            assert!(text.contains(needle), "{needle}");
        }
        for banned in ["[RootSignature", "[noinline]", "f32tof16("] {
            assert!(!text.contains(banned), "{banned}");
        }
    }
}

// ---------------------------------------------------------------------------------------------
// X16 (2026-12-28, the to-do list's item 12; Desktop tomorrow list 6b; the cut plan's PO-P1):
// `CMAC_AMD_COMPOSITE_FMA`. The final picture's full-screen composite (pixel 7c649c422f6208e4,
// phase 15, about 0.357 ms at 3840x2160) runs our hand replacement on AMD. Its source writes
// `precise` on 15 of its 127 mads, and dxc carries the mark back onto 170 of its 177 FMads, which
// AMD's compiler then lowers as a multiply and an add (two roundings); the translation and the
// console fuse them (one rounding). `apps/cmac/build.rs` copies the replacement's own two builds
// with that mark taken off their FMads (and off nothing else) into `amd-fma-7c64/` and its
// `heap-2097152/`; `crate::shader_replace::take_amd_composite_fma` takes them only on an AMD card
// with this switch. NOT bit-identical to today's AMD picture (about 170 operations round once,
// toward the console): picture-changing, so off by default until the user has seen pictures.
// Never read on another card; NVIDIA keeps its own `user-zero/` build.
// ---------------------------------------------------------------------------------------------

/// The switch (an on word: `1`, `on`, `true`, `yes`). Not in [`super::AMD_DEFAULT_ON`].
pub const COMPOSITE_FMA: &str = "CMAC_AMD_COMPOSITE_FMA";

/// The program whose replacement it swaps (lower-case hash, as the replacements' folder names it).
pub const COMPOSITE_FMA_PROGRAM: &str = "7c649c422f6208e4";

/// RGA gfx1100 (2.15.1, with vertex 7affbd5bbaa830f3, R10G10B10A2_UNORM target), both heaps the
/// same: (static VALU, fused v_fma/v_fmac) of the replacement's own build and of the fused one
/// (2026-12-28: 1,230 / 7 -> 1,060 / 172; v_mul_f32 276 -> 107, v_add/sub_f32 284 -> 118).
pub const COMPOSITE_FMA_RGA: [(u32, u32); 2] = [(1230, 7), (1060, 172)];

/// The FMads of the replacement's builds: (all, with dxc's precise mark) before the step; after
/// it none is marked, and the 142 other marks stay (2026-12-28, `fmad_unmark` counts).
pub const COMPOSITE_FMA_FMADS: (u32, u32) = (177, 170);

/// Black-box code: the switch read on an AMD card with it set (once, when the replacement folder
/// is read). aux = [`CompositeFma::code`]; p0 = the program's hash; p1 = taken (0/1); p2 = its
/// wide heap's build taken too (0/1); p3 = `pack_u32x2(VALU before, VALU after)` from
/// [`COMPOSITE_FMA_RGA`].
pub const EV_COMPOSITE_FMA: u16 = 779;

/// What became of the fused build (event 779's aux).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompositeFma {
    /// The fused build (and its wide heap's, where the program has one) is the program's file now.
    Taken,
    /// No fused build in `amd-fma-7c64/` (or none in its `heap-2097152/` where the program has a
    /// wide build: a wide heap would then run the unfused one, so nothing is taken).
    NoBuild,
    /// The fused build does not load, or its bindings or 16-bit use differ from the program's own
    /// build (the log says why).
    Refused,
    /// The folder has no replacement for the program: nothing to swap.
    NoReplacement,
}

impl CompositeFma {
    pub const fn code(self) -> u16 {
        match self {
            Self::Taken => 1,
            Self::NoBuild => 2,
            Self::Refused => 3,
            Self::NoReplacement => 4,
        }
    }
}

/// Whether the fused build is wanted, the card and the switch given; the switch is read only on an
/// AMD card (pure, for the tests).
pub fn composite_fma_for(amd: bool, asked: impl FnOnce() -> bool) -> bool {
    amd && asked()
}

/// Whether this run takes the composite's fused build: `CMAC_AMD_COMPOSITE_FMA` on an AMD card.
/// Off by default; on any other card the variable is not read. Read once, so the folder's identity
/// and the files agree.
pub fn composite_fma() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| composite_fma_for(super::amd(), || super::switch(COMPOSITE_FMA)))
}

/// The log line and the meta `amd.replacement.7c64`.
pub fn composite_fma_line(why: CompositeFma, wide: bool) -> String {
    let [(v0, f0), (v1, f1)] = COMPOSITE_FMA_RGA;
    match why {
        CompositeFma::Taken => format!(
            "7c64 composite: fused build on, VALU {v0} -> {v1}, fused {f0} -> {f1} (RGA gfx1100; amd-fma-7c64{})",
            if wide { ", both heaps" } else { "" }
        ),
        why => format!("7c64 composite: fused build asked, not used ({why:?}); its own build runs"),
    }
}

/// Says what became of the build: once in the log, as the black box's meta `amd.replacement.7c64`
/// and as event 779. Called by `crate::shader_replace` only when [`composite_fma`] is on.
pub fn note_composite_fma(why: CompositeFma, wide: bool) {
    let line = composite_fma_line(why, wide);
    if why == CompositeFma::Taken {
        tracing::info!(program = COMPOSITE_FMA_PROGRAM, wide, "{line} ({COMPOSITE_FMA}, AMD only; not bit-identical: single rounding)");
    } else {
        tracing::warn!(program = COMPOSITE_FMA_PROGRAM, ?why, "{line} ({COMPOSITE_FMA}, AMD only)");
    }
    mudskipper_blackbox::set_meta("amd.replacement.7c64", &line);
    let [(v0, _), (v1, _)] = COMPOSITE_FMA_RGA;
    super::event(
        EV_COMPOSITE_FMA,
        why.code(),
        [
            hash_word(COMPOSITE_FMA_PROGRAM),
            u64::from(why == CompositeFma::Taken),
            u64::from(wide),
            mudskipper_blackbox::payload::pack_u32x2(u64::from(v0), u64::from(v1)),
        ],
    );
}

#[cfg(test)]
mod composite_fma_tests {
    use super::*;

    #[test]
    fn composite_fma_is_amd_only_and_off_by_default() {
        assert!(!composite_fma_for(false, || panic!("not read off AMD")));
        assert!(!composite_fma_for(true, || false));
        assert!(composite_fma_for(true, || true));
        super::super::test_card(false, || assert!(!super::super::switch(COMPOSITE_FMA)));
        // Not an AMD default: unset, it is off on every card.
        assert!(!super::super::AMD_DEFAULT_ON.contains(&COMPOSITE_FMA));
        if std::env::var_os(COMPOSITE_FMA).is_none() {
            assert!(!composite_fma());
        }
        assert!(COMPOSITE_FMA.starts_with(super::super::PREFIX));
        assert!(super::super::plan_code(EV_COMPOSITE_FMA) && (772..=779).contains(&EV_COMPOSITE_FMA));
        assert!(
            ![EV_RT_REPLACE_ONLY, EV_RT_REPLACE_TAKEN, EV_HEAP_MERGE_6D7F, 775, 776, EV_RAYBIN_SCAN, EV_HAND_39F0]
                .contains(&EV_COMPOSITE_FMA)
        );
        let codes = [CompositeFma::Taken, CompositeFma::NoBuild, CompositeFma::Refused, CompositeFma::NoReplacement]
            .map(CompositeFma::code);
        assert_eq!(codes, [1, 2, 3, 4]);
    }

    #[test]
    fn composite_fma_line_says_the_rga_numbers() {
        assert_eq!(
            composite_fma_line(CompositeFma::Taken, true),
            "7c64 composite: fused build on, VALU 1230 -> 1060, fused 7 -> 172 (RGA gfx1100; amd-fma-7c64, both heaps)"
        );
        assert!(composite_fma_line(CompositeFma::NoBuild, false).ends_with("(NoBuild); its own build runs"));
        let [(v0, f0), (v1, f1)] = COMPOSITE_FMA_RGA;
        assert!(v1 < v0 && f1 > f0);
        let (all, marked) = COMPOSITE_FMA_FMADS;
        assert!(marked <= all && f1 <= all);
    }

    // The composite's source still has precise mads (the reason for the step) and keeps the
    // colour table's guard; it is still a replacement the folder holds (so the swap has a file).
    #[test]
    fn composite_source_is_the_one_the_step_is_for() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../shaders/replace")
            .join(format!("{COMPOSITE_FMA_PROGRAM}.pixel.hlsl"));
        let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        assert!(text.contains("precise float"));
        assert!(text.contains("mad("));
        assert!(text.contains("lut_finite") && text.contains("lut_log2"));
        assert!(!text.contains("[noinline]"), "a [noinline] source goes to amd-inlined/ instead");
    }
}
