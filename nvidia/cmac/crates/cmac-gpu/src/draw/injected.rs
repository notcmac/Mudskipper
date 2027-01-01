//! risk-8 (the next plan's wave N1, np-n1risk 2026-12-27): a state-restore test for every pass the
//! layer injects into a title's list between the title's own commands. Each such pass sets state of
//! its own (root signature, descriptor heaps, pipeline, root arguments, and for a draw pass render
//! targets and the fixed-function state); the title's next draw or dispatch must find the title's
//! again. The draw state's bind cache (`host_pipeline`, `host_roots`, `host_heaps`, `Sent`) is what
//! decides whether the bind sets them, so each pass must tell the state what it set, through one of
//! three restores:
//!
//! - [`Restore::OwnCompute`] (`State::own_compute_set`): compute root signature and pipeline
//!   forgotten; the bind sets both, and with the signature every compute root argument.
//! - [`Restore::ComputeLost`] (`State::host_compute_lost`): the same, and the shared clamp run.
//! - [`Restore::Full`] (`State::after_foreign`, or `HostList::pass_state_left` at the next bind;
//!   both `State::set_again`): everything forgotten (`State::forget_binds`), then the title's
//!   targets, topology, viewports, scissors, blend factor, stencil reference and depth bounds set
//!   again on the list.
//!
//! The tests here: (1) every registered pass's restore covers what it sets, and the file it names
//! (`restore_in`) holds a call of that restore; (2) each restore, run on
//! a real `State`, makes the next bind set what the model says (heaps, both signatures, pipeline,
//! root arguments); (3) every call in this crate's sources that sets a root signature, heaps or a
//! pipeline is accounted for, file by file ([`SITES`]): a new pass fails the test until it is
//! registered with its restore. Nothing here runs in the exe.
//!
//! The passes yet to come (onewave-1 step 2's predicate writer) register here before they are
//! built; [`PLANNED`] holds what they must restore.

use super::State;

/// What a pass sets on the title's list.
pub(super) const ROOT_COMPUTE: u32 = 1;
pub(super) const ROOT_GRAPHICS: u32 = 2;
pub(super) const PIPELINE: u32 = 4;
pub(super) const HEAPS: u32 = 8;
/// Root arguments of the bind point(s) whose signature it set (a signature set drops them all).
pub(super) const ARGS: u32 = 16;
/// Render targets, viewports, scissors, topology, blend factor, stencil reference, depth bounds.
pub(super) const FIXED: u32 = 32;

/// How a pass tells the draw state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Restore {
    OwnCompute,
    ComputeLost,
    Full,
}

impl Restore {
    /// What the next bind sets again after it (the model the real-state test checks).
    pub(super) const fn covers(self) -> u32 {
        match self {
            Self::OwnCompute | Self::ComputeLost => ROOT_COMPUTE | PIPELINE | ARGS,
            Self::Full => ROOT_COMPUTE | ROOT_GRAPHICS | PIPELINE | HEAPS | ARGS | FIXED,
        }
    }

    /// Runs the real restore on `state` (the parts that need no list: `Full`'s list half is the
    /// title's fixed state set again, which `set_again` records).
    pub(super) fn run(self, state: &mut State) {
        match self {
            Self::OwnCompute => state.own_compute_set(),
            Self::ComputeLost => state.host_compute_lost(),
            Self::Full => state.forget_binds(),
        }
    }

    /// The calls that are this restore (a method call, so never its definition): a registered
    /// pass's [`Pass::restore_in`] holds one of them.
    pub(super) const fn calls(self) -> &'static [&'static str] {
        match self {
            Self::OwnCompute => &[".own_compute_set()"],
            Self::ComputeLost => &[".host_compute_lost()"],
            Self::Full => &[".after_foreign(", ".pass_state_left()"],
        }
    }
}

/// A pass injected into a title list.
#[derive(Clone, Copy, Debug)]
pub(super) struct Pass {
    pub(super) name: &'static str,
    /// The source file (under `src/`) that records it.
    pub(super) file: &'static str,
    pub(super) sets: u32,
    pub(super) restore: Restore,
    /// The source file (under `src/`) that calls the restore: the test reads it for one of
    /// [`Restore::calls`].
    pub(super) restore_in: &'static str,
    /// Where the restore is called [read in code].
    pub(super) restored_at: &'static str,
}

const COMPUTE_PASS: u32 = ROOT_COMPUTE | PIPELINE | ARGS;
const COMPUTE_PASS_HEAP: u32 = COMPUTE_PASS | HEAPS;

/// Every pass injected into a title list today.
pub(super) const PASSES: &[Pass] = &[
    Pass { name: "indirect clamp", file: "indirect.rs", sets: COMPUTE_PASS, restore: Restore::OwnCompute, restore_in: "draw.rs", restored_at: "draw.rs dispatch preparing (own_compute_set)" },
    Pass { name: "indirect record check (diagnostics)", file: "indirect.rs", sets: COMPUTE_PASS, restore: Restore::OwnCompute, restore_in: "draw.rs", restored_at: "draw.rs dispatch preparing (own_compute_set)" },
    Pass { name: "unfilled commands blanked (CMAC_BLANK_UNFILLED)", file: "indirect.rs", sets: COMPUTE_PASS, restore: Restore::OwnCompute, restore_in: "draw.rs", restored_at: "draw.rs dispatch preparing (own_compute_set)" },
    Pass { name: "runaway dispatches left out (CMAC_DISPATCH_CAP)", file: "indirect.rs", sets: COMPUTE_PASS, restore: Restore::OwnCompute, restore_in: "draw.rs", restored_at: "draw.rs dispatch preparing (own_compute_set)" },
    Pass { name: "p12-g2 empty-count dispatch", file: "indirect.rs", sets: COMPUTE_PASS, restore: Restore::OwnCompute, restore_in: "draw.rs", restored_at: "draw.rs dispatch preparing (own_compute_set)" },
    Pass { name: "ray-tracing build passes", file: "rt.rs", sets: COMPUTE_PASS, restore: Restore::ComputeLost, restore_in: "rt.rs", restored_at: "rt.rs record / copy (host_compute_lost)" },
    Pass { name: "depth-plane twin pass", file: "host.rs", sets: ROOT_GRAPHICS | PIPELINE | HEAPS | ARGS | FIXED, restore: Restore::Full, restore_in: "draw.rs", restored_at: "HostList::twin_out pass_state -> bind set_again" },
    Pass { name: "light passes after a dispatch", file: "light.rs", sets: COMPUTE_PASS_HEAP, restore: Restore::Full, restore_in: "draw.rs", restored_at: "draw.rs after the dispatch (after_foreign)" },
    Pass { name: "light chroma scrub", file: "light.rs", sets: COMPUTE_PASS_HEAP, restore: Restore::Full, restore_in: "draw.rs", restored_at: "draw.rs after the dispatch (after_foreign)" },
    Pass { name: "light smoke clean-up", file: "light/smoke.rs", sets: COMPUTE_PASS_HEAP, restore: Restore::Full, restore_in: "draw.rs", restored_at: "draw.rs after the dispatch (after_foreign)" },
    Pass { name: "B3 twin check (variant, original, compare)", file: "tune/check/record.rs", sets: COMPUTE_PASS, restore: Restore::Full, restore_in: "draw/check.rs", restored_at: "draw/check.rs check_finish (after_foreign)" },
    Pass { name: "raw reflections energy pass", file: "rrraw/energy.rs", sets: COMPUTE_PASS_HEAP, restore: Restore::Full, restore_in: "draw.rs", restored_at: "draw.rs raw_dispatched (after_foreign)" },
    Pass { name: "ray reconstruction guides", file: "rr/convert.rs", sets: COMPUTE_PASS_HEAP, restore: Restore::Full, restore_in: "dlss.rs", restored_at: "dlss.rs / draw.rs keep_rr_water (after_foreign)" },
    Pass { name: "sharpening after the upscaler", file: "sharpen.rs", sets: COMPUTE_PASS_HEAP, restore: Restore::Full, restore_in: "sharpen.rs", restored_at: "sharpen.rs (after_foreign)" },
];

/// A planned pass's file, before it is built.
pub(super) const NOT_BUILT: &str = "(not built)";

/// Passes the plan will inject, with what they must restore (registered before they are built).
pub(super) const PLANNED: &[Pass] = &[Pass {
    name: "onewave-1 step 2 predicate writer",
    file: NOT_BUILT,
    sets: COMPUTE_PASS,
    restore: Restore::OwnCompute,
    restore_in: NOT_BUILT,
    restored_at: "(to be called where it is recorded)",
}];

/// What a file's calls are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    /// Passes injected into title lists ([`PASSES`] names them).
    Injected,
    /// The title's own bind (`State::bind`).
    TitleBind,
    /// Lists of the layer's own (reset by it), present, overlay or frame generation's lists, or the
    /// layer's own work after the title's last command; not between title commands [read in code:
    /// the module docs and the list each call records into].
    OwnList,
    /// Test code only.
    Test,
    /// Named in a comment only.
    Comment,
}

/// Every source file with a call that sets a root signature, heaps or a pipeline, how many such
/// calls it has, and what they are. (Counted lexically: `SetComputeRootSignature(`,
/// `SetGraphicsRootSignature(`, `SetDescriptorHeaps(`, `SetPipelineState(`, `SetPipelineState1(`.)
pub(super) const SITES: &[(&str, usize, Kind)] = &[
    ("indirect.rs", 6, Kind::Injected),
    ("light.rs", 6, Kind::Injected),
    // The purple-smoke clean-up after the see-through light's dispatch (in-dev-2.2.5, 2026-12-25).
    ("light/smoke.rs", 3, Kind::Injected),
    // Two in `Pass::bind`; one in a self test on a list of its own.
    ("rt.rs", 3, Kind::Injected),
    // Three in `record_plane_pass`; six on the card-copy hash and compare lists the layer resets.
    ("host.rs", 9, Kind::Injected),
    ("tune/check/record.rs", 4, Kind::Injected),
    ("rrraw/energy.rs", 3, Kind::Injected),
    ("rr/convert.rs", 3, Kind::Injected),
    ("sharpen.rs", 9, Kind::Injected),
    ("draw.rs", 4, Kind::TitleBind),
    // Its own compute queue and list, made once (in-dev-2.2.5, `CMAC_CARD_AWAKE`).
    ("cardawake.rs", 1, Kind::OwnList),
    ("cardsend.rs", 2, Kind::OwnList),
    ("detile_gpu.rs", 2, Kind::OwnList),
    ("host/scatter.rs", 2, Kind::OwnList),
    ("dlss/nr.rs", 3, Kind::OwnList),
    ("framewarp/field.rs", 3, Kind::OwnList),
    ("framewarp/margin.rs", 3, Kind::OwnList),
    ("framewarp/native.rs", 3, Kind::OwnList),
    ("gdfg.rs", 4, Kind::OwnList),
    // (3 + TILES' own pipeline and the cut pass's ahead of the slide's (set once after both), on the same list and
    // root signature, CMAC_AMD_MUDVISION_TILES and CMAC_AMD_MUDVISION_CUTS, 2026-12-31.)
    ("gdfg/mudvision/slide.rs", 5, Kind::OwnList),
    // (Mud-Vision's BACK mask and keep passes, their own heap, on either slide path's list before its passes set
    // theirs, 2026-12-31.)
    ("gdfg/mudvision/back.rs", 3, Kind::OwnList),
    // (5 + the shadows' follow field's own heap, made or reused, on either slide path's list, 2026-12-30; + the slide
    // recorder's decision pass's own heap, set before it and the edge passes' heap set back after it, on the gap
    // path's list, only with CMAC_AMD_MUDVISION_SLIDECAP_INPUTS, 2026-12-31.)
    ("gdfg/gapframe.rs", 9, Kind::OwnList),
    ("mvfg.rs", 6, Kind::OwnList),
    ("overlay.rs", 2, Kind::OwnList),
    ("overlay/stage.rs", 4, Kind::OwnList),
    // The loading watch's count on the card, on the present's copy list before the overlay draws
    // set their own (AMD cards, `CMAC_AMD_LOADING_CARD_COUNT`, 2026-12-29).
    ("overlay/loading/card_count.rs", 2, Kind::OwnList),
    ("planes.rs", 3, Kind::OwnList),
    ("pipeline/prebind.rs", 1, Kind::OwnList),
    ("rt/native.rs", 3, Kind::OwnList),
    // The picture under the menu, on the layer's overlay list; its self test on a list of its own (in-dev-2.2.5).
    ("slfg/panel.rs", 3, Kind::OwnList),
    ("amd_speed/shader_replace/d16_probe.rs", 3, Kind::Test),
    ("amd_speed/shader_replace/ei_micro.rs", 6, Kind::Test),
    ("amd_speed/shader_replace/ei_micro/classes.rs", 4, Kind::Test),
    ("amd_speed/shader_replace/narrow_probe.rs", 2, Kind::Test),
    ("pipeline/blobs/hardware_test.rs", 2, Kind::Test),
    ("shader_replace/picture_tests.rs", 3, Kind::Test),
    ("tune/check/hardware_test.rs", 5, Kind::Test),
    ("tune/check/draws.rs", 2, Kind::Comment),
];

const SETTERS: [&str; 5] =
    ["SetComputeRootSignature(", "SetGraphicsRootSignature(", "SetDescriptorHeaps(", "SetPipelineState(", "SetPipelineState1("];

/// The setter calls in `text`. Pure.
pub(super) fn setter_calls(text: &str) -> usize {
    // (`SetPipelineState(` is not a prefix of `SetPipelineState1(`: each is counted once.)
    SETTERS.iter().map(|s| text.matches(s).count()).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_pass_restores_what_it_sets() {
        for p in PASSES.iter().chain(PLANNED) {
            let missing = p.sets & !p.restore.covers();
            assert_eq!(missing, 0, "{}: sets {:#x} that {:?} does not restore ({})", p.name, missing, p.restore, p.restored_at);
            // A signature set drops that bind point's arguments: a pass that sets one says so.
            if p.sets & (ROOT_COMPUTE | ROOT_GRAPHICS) != 0 {
                assert_ne!(p.sets & ARGS, 0, "{}", p.name);
            }
        }
    }

    fn source(rel: &str) -> String {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src").join(rel);
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
    }

    /// Every registered pass's restore is really called where the registry says: the file holds
    /// one of the restore's method calls.
    #[test]
    fn every_pass_calls_its_restore() {
        for p in PASSES {
            let text = source(p.restore_in);
            assert!(
                p.restore.calls().iter().any(|c| text.contains(c)),
                "{}: {} calls none of {:?} ({})",
                p.name,
                p.restore_in,
                p.restore.calls(),
                p.restored_at
            );
        }
        for p in PLANNED {
            assert_eq!((p.file, p.restore_in), (NOT_BUILT, NOT_BUILT), "{}: built: register it in PASSES", p.name);
        }
    }

    #[test]
    fn a_restore_call_is_a_call_not_its_definition() {
        for r in [Restore::OwnCompute, Restore::ComputeLost, Restore::Full] {
            for c in r.calls() {
                assert!(c.starts_with('.'), "{c}");
            }
        }
        assert!(!"fn own_compute_set(&mut self)".contains(Restore::OwnCompute.calls()[0]));
    }

    #[test]
    fn a_heap_change_forgets_both_signatures() {
        let mut s = bound();
        s.heaps = [0x30, 0x20];
        assert_eq!(next_bind_sets(&mut s), HEAPS | ROOT_GRAPHICS | ROOT_COMPUTE | ARGS);
        assert_eq!(s.host_heaps, s.heaps);
    }

    #[test]
    fn every_injected_file_has_a_pass_and_every_pass_an_injected_file() {
        for p in PASSES {
            assert!(SITES.iter().any(|(f, _, k)| *f == p.file && *k == Kind::Injected), "{}: {}", p.name, p.file);
        }
        for (f, _, k) in SITES {
            if *k == Kind::Injected {
                assert!(PASSES.iter().any(|p| p.file == *f), "{f}: no pass registered");
            }
        }
    }

    /// A state with everything the title bound known to the bind cache.
    fn bound() -> State {
        let mut s = State::default();
        s.heaps = [0x10, 0x20];
        s.host_heaps = s.heaps;
        s.bind_root_if_changed(false, 7, || {});
        s.bind_root_if_changed(true, 9, || {});
        s.host_pipeline = 0x55;
        let words = [1, 2, 3, 4];
        assert_eq!(s.sent.update_constants(false, 0, &words), 0..4);
        assert_eq!(s.sent.update_constants(true, 0, &words), 0..4);
        s
    }

    /// What the next bind sets on `s`, as the bind cache decides it (`State::bind`'s tests on the
    /// same fields): heaps, each signature, the pipeline, and each bind point's arguments.
    fn next_bind_sets(s: &mut State) -> u32 {
        let mut sets = 0;
        // (`bind`'s own heap rule: a heap change forgets both signatures, so drops the arguments.)
        s.bind_heaps_if_changed(|_| sets |= HEAPS);
        let mut graphics = false;
        s.bind_root_if_changed(false, 7, || graphics = true);
        let mut compute = false;
        s.bind_root_if_changed(true, 9, || compute = true);
        if graphics {
            sets |= ROOT_GRAPHICS;
        }
        if compute {
            sets |= ROOT_COMPUTE;
        }
        if s.host_pipeline != 0x55 {
            sets |= PIPELINE;
        }
        let words = [1, 2, 3, 4];
        if s.sent.update_constants(false, 0, &words) == (0..4) || s.sent.update_constants(true, 0, &words) == (0..4) {
            sets |= ARGS;
        }
        sets
    }

    #[test]
    fn nothing_is_set_again_without_a_restore() {
        let mut s = bound();
        assert_eq!(next_bind_sets(&mut s), 0);
    }

    #[test]
    fn each_restore_makes_the_next_bind_set_what_the_model_says() {
        for r in [Restore::OwnCompute, Restore::ComputeLost, Restore::Full] {
            let mut s = bound();
            r.run(&mut s);
            // (FIXED is `set_again`'s list half, recorded on the list after `forget_binds`.)
            assert_eq!(next_bind_sets(&mut s), r.covers() & !FIXED, "{r:?}");
        }
    }

    #[test]
    fn the_full_restore_forgets_the_inputs_too() {
        let mut s = bound();
        Restore::Full.run(&mut s);
        assert!(s.input_vertex.is_none() && s.input_index.is_none() && s.host_vertex.list.is_none());
        assert!(s.clamp_run.is_none());
    }

    #[test]
    fn setter_calls_are_counted_once_each() {
        assert_eq!(setter_calls("l.SetPipelineState(x); l.SetPipelineState1(y); `SetPipelineState`"), 2);
        assert_eq!(setter_calls("SetDescriptorHeaps(&h); SetComputeRootSignature(&r); SetGraphicsRootSignature(&r)"), 3);
    }

    /// Every setter call in this crate's sources is in [`SITES`], with its file's count.
    #[test]
    fn every_setter_call_in_the_sources_is_accounted_for() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut found: Vec<(String, usize)> = Vec::new();
        let mut stack = vec![src.clone()];
        while let Some(dir) = stack.pop() {
            for e in std::fs::read_dir(&dir).expect("the source folder") {
                let path = e.expect("an entry").path();
                if path.is_dir() {
                    stack.push(path);
                } else if path.extension().is_some_and(|x| x == "rs") {
                    let rel = path.strip_prefix(&src).unwrap().to_string_lossy().replace('\\', "/");
                    if rel == "draw/injected.rs" {
                        continue;
                    }
                    let n = setter_calls(&std::fs::read_to_string(&path).expect("a source file"));
                    if n != 0 {
                        found.push((rel, n));
                    }
                }
            }
        }
        found.sort();
        let mut want: Vec<(String, usize)> = SITES.iter().map(|(f, n, _)| ((*f).to_owned(), *n)).collect();
        want.sort();
        assert_eq!(found, want, "a call that sets a root signature, heaps or a pipeline was added or moved: register it");
    }
}
