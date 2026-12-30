//! The seams' off path (registry step 0, 2026-12-26): on another card than AMD's, or with a
//! switch unset, nothing is on, nothing counts and no row is added.

use super::*;

#[test]
fn a_switch_is_on_only_asked_and_on_an_amd_card() {
    assert!(on_for(true, true));
    assert!(!on_for(true, false), "never on another card than AMD's");
    assert!(!on_for(false, true), "off by default");
    assert!(!on_for(false, false));
}

#[test]
fn an_unset_switch_is_off_on_any_card() {
    // No such variable is ever set.
    const NAME: &str = "CMAC_AMD_REGISTRY_TEST_NEVER_SET";
    for amd in [false, true] {
        test_card(amd, || {
            assert!(!switch(NAME));
            let s = Switch::new(NAME);
            assert!(!s.asked());
            assert!(!s.on());
        });
    }
}

#[test]
fn a_set_switch_is_off_on_another_card() {
    const NAME: &str = "CMAC_AMD_REGISTRY_TEST_SET";
    // SAFETY: this test's own variable, read by nothing else.
    unsafe { std::env::set_var(NAME, "1") };
    test_card(false, || {
        assert!(!switch(NAME), "set, but not an AMD card");
        let s = Switch::new(NAME);
        assert!(s.asked());
        assert!(!s.on());
    });
    test_card(true, || {
        assert!(switch(NAME));
        assert!(Switch::new(NAME).on());
    });
}

#[test]
fn w0_counters_do_no_work_off() {
    test_card(false, || {
        let c = w0::Counter::new();
        c.add_if(false, 5);
        assert_eq!(c.get(), 0, "off: the counter does not count");
        // The switch is unset in tests and the card is not AMD's here: off.
        assert!(!W0_FOR_TEST.on());
        c.add_if(W0_FOR_TEST.on(), 3);
        assert_eq!(c.take(), 0);
    });
    let c = w0::Counter::new();
    c.add_if(true, 2);
    c.add_if(true, 3);
    assert_eq!(c.take(), 5);
    assert_eq!(c.get(), 0);
}

/// `w0::on` itself, as a local (the module's `static` would keep its first reading).
static W0_FOR_TEST: Switch = Switch::new(w0::SWITCH);

#[test]
fn w0_reads_its_switch_on_an_amd_card_only() {
    assert_eq!(w0::SWITCH, "CMAC_AMD_W0_COUNTERS");
    assert!(w0::SWITCH.starts_with(PREFIX));
}

#[test]
fn no_lane_adds_a_card_row_at_step_0() {
    let mut rows: Vec<CardRow> = vec![(1.0, 2.0, 3.0, "a kind".to_owned())];
    let before = rows.clone();
    card_rows(100.0, &mut rows);
    assert_eq!(rows, before, "the costs line is as it was");
}

#[test]
fn every_lane_code_is_the_plans() {
    use mudskipper_blackbox::schema::reserved_events::SPEED_PLAN;
    for (range, _) in SPEED_PLAN {
        for code in range.clone() {
            assert!(plan_code(code), "{code}");
        }
    }
    assert!(!plan_code(405), "worst frames is the black box's own");
}

/// The AMD defaults table (Stage C, 2026-12-27): each name is the plan's, unset it is asked for, and
/// it is still on only on an AMD card, so another card's path is as it was.
#[test]
fn the_amd_defaults_are_on_only_on_an_amd_card() {
    assert_eq!(AMD_DEFAULT_ON, ["CMAC_AMD_TLS_PLAN_PARALLEL", "CMAC_AMD_TILES_FIRST", "CMAC_AMD_KEPT_MIPS_DEFAULT", "CMAC_AMD_INDIRECT_SIBLINGS", "CMAC_AMD_RAYBIN_SCAN", "CMAC_AMD_RAYBIN_9D1D", "CMAC_AMD_SLOT_BATCH", "CMAC_AMD_39F0_HAND", "CMAC_AMD_KEPT_MIPS_LIVE", "CMAC_AMD_LOADING_READ_ASIDE", "CMAC_AMD_LOADING_FLIGHT_END", "CMAC_AMD_TWIN_OUT_SKIP", "CMAC_AMD_LOADING_CARD_COUNT", "CMAC_AMD_RT_UNBUILT_VIEW_EMPTY", "CMAC_AMD_HEAP_SAME"]);
    // (2026-12-29, waste hunt defaults on for amd: CMAC_AMD_LOADING_CARD_COUNT joined after its
    // hardware check flight showed 96 checked, 0 differed; its own check at a run's start stays.)
    // (2026-12-28, phase 3 bundle: the RDNA 3 table, asked unset on an RDNA 3 card alone)
    assert_eq!(AMD_DEFAULT_ON_RDNA3, ["CMAC_AMD_XR1_PLACE"]);
    for name in AMD_DEFAULT_ON_RDNA3 {
        assert!(default_for(name, true) && !default_for(name, false), "{name}");
        assert!(!AMD_DEFAULT_ON.contains(name), "{name}: in one table");
    }
    for name in AMD_DEFAULT_ON {
        assert!(name.starts_with(PREFIX), "{name}");
        assert!(std::env::var_os(name).is_none(), "{name}: never set in tests");
        assert!(asked_for(name), "{name}: unset, the table asks for it");
        assert!(on_for(asked_for(name), true), "{name}: on on an AMD card");
        assert!(!on_for(asked_for(name), false), "{name}: never on another card");
    }
    // A switch not in the table is still off unset.
    assert!(!asked_for("CMAC_AMD_REGISTRY_TEST_NEVER_SET"));
}

/// What is read of switch `name` for `said` (`None`: unset, else set to an on word or to an off one),
/// by `read_asked`'s own [`answers`], with no environment read.
fn reads(name: &str, said: Option<bool>, rdna3: bool) -> Asked {
    answers(name, said.is_some(), said.unwrap_or_else(|| default_for(name, rdna3)))
}

/// [`reads`] on one kind of card.
fn answer(name: &str, said: Option<bool>, rdna3: bool, amd: bool) -> bool {
    reads(name, said, rdna3).on(amd)
}

/// The step from what the environment said to both cards' answers, by value: a wrong `set` or
/// `asked` handed on, or the two cards changed over, fails here.
#[test]
fn what_was_read_answers_for_both_kinds_of_card() {
    // (name; `set`, `asked`; on an AMD card, on another)
    let cases = [
        // A trial name (an AMD default too): unset, set on, set off.
        ("CMAC_AMD_TILES_FIRST", (false, true), (true, false)),
        ("CMAC_AMD_TILES_FIRST", (true, true), (true, true)),
        ("CMAC_AMD_TILES_FIRST", (true, false), (false, false)),
        // An AMD default that is no trial name.
        ("CMAC_AMD_TLS_PLAN_PARALLEL", (false, true), (true, false)),
        ("CMAC_AMD_TLS_PLAN_PARALLEL", (true, true), (true, false)),
        ("CMAC_AMD_TLS_PLAN_PARALLEL", (true, false), (false, false)),
        // A name on no list.
        ("CMAC_AMD_REGISTRY_TEST_NEVER_SET", (false, false), (false, false)),
        ("CMAC_AMD_REGISTRY_TEST_NEVER_SET", (true, true), (true, false)),
        ("CMAC_AMD_REGISTRY_TEST_NEVER_SET", (true, false), (false, false)),
    ];
    for (name, (set, asked), (amd, other)) in cases {
        let read = answers(name, set, asked);
        assert_eq!((read.amd, read.other), (amd, other), "{name}: set {set}, asked {asked}");
        assert_eq!((read.on(true), read.on(false), read.any()), (amd, other, amd || other), "{name}: set {set}, asked {asked}");
        if !set {
            assert_eq!(asked, default_for(name, false), "{name}: unset, asked for by the AMD defaults table alone");
        }
    }
}

/// The NVIDIA lists (2026-12-29) change nothing on an AMD card: each default answers there as
/// `on_for` alone did, and its log lines are the ones they were.
#[test]
fn the_nvidia_lists_change_nothing_on_an_amd_card() {
    assert_eq!(
        (AMD_DEFAULT_ON.len(), AMD_DEFAULT_ON_RDNA3.len()),
        (15, 1),
        "the AMD defaults are counted here on purpose: if a merge added or took out one, update this count, it is no fault"
    );
    for rdna3 in [false, true] {
        for name in AMD_DEFAULT_ON {
            assert!(answer(name, None, rdna3, true), "{name}: unset, on");
        }
        for name in AMD_DEFAULT_ON_RDNA3 {
            assert_eq!(answer(name, None, rdna3, true), rdna3, "{name}: unset, on on RDNA 3 alone");
        }
        for name in AMD_DEFAULT_ON.iter().chain(AMD_DEFAULT_ON_RDNA3).chain(NVIDIA_TRIAL).chain(NVIDIA_DEFAULT_ON) {
            assert!(answer(name, Some(true), rdna3, true), "{name}: set on");
            assert!(!answer(name, Some(false), rdna3, true), "{name}: set off");
            for on in [false, true] {
                assert_eq!(words(name, true, on, true), "the AMD speed plan's switch (AMD cards only)");
                assert_eq!(
                    words(name, false, on, true),
                    "the AMD speed plan's switch, on by the AMD defaults table (AMD cards only; =0 turns it off)"
                );
            }
        }
    }
}

/// With nothing typed nothing is on on a card that is not AMD's, and the log says what it said.
#[test]
fn nothing_is_on_by_default_on_another_card() {
    assert!(NVIDIA_DEFAULT_ON.is_empty(), "a part joins after its flight, and this test with it");
    for name in AMD_DEFAULT_ON.iter().chain(AMD_DEFAULT_ON_RDNA3).chain(NVIDIA_TRIAL) {
        for rdna3 in [false, true] {
            assert!(!answer(name, None, rdna3, false), "{name}: unset, off");
        }
        assert_eq!(
            words(name, false, false, false),
            "the AMD speed plan's switch, on by the AMD defaults table (AMD cards only; =0 turns it off)"
        );
    }
}

#[test]
fn a_trial_name_is_on_on_another_card_only_when_typed() {
    assert_eq!(
        NVIDIA_TRIAL,
        [
            "CMAC_AMD_TILES_FIRST",
            "CMAC_AMD_SLOT_BATCH",
            "CMAC_AMD_TWIN_OUT_SKIP",
            "CMAC_AMD_LOADING_CARD_COUNT",
            "CMAC_AMD_RT_SKIP_DEAD_POST",
            "CMAC_AMD_CLEAR_HINT",
            "CMAC_AMD_WINDOW_MASK_ONCE",
            "CMAC_AMD_SKIP_SAME_TARGETS",
            "CMAC_AMD_FOLD_BARRIER_LISTS",
            "CMAC_AMD_QUERY_IDLE_KEEP",
        ]
    );
    for name in NVIDIA_TRIAL {
        assert!(!answer(name, None, false, false), "{name}: unset, off");
        assert!(answer(name, Some(true), false, false), "{name}: an on word, on");
        assert!(!answer(name, Some(false), false, false), "{name}: an off word, off");
        assert!(words(name, true, true, false).ends_with("a trial on a card that is not AMD's: on"));
        assert!(words(name, true, false, false).ends_with("a trial on a card that is not AMD's: off"));
    }
    // A name on neither list: off whatever is set, an AMD default too.
    for name in ["CMAC_AMD_REGISTRY_TEST_NEVER_SET", "CMAC_AMD_TLS_PLAN_PARALLEL", "CMAC_AMD_HEAP_SAME", "CMAC_AMD_XR1_PLACE"] {
        for said in [None, Some(true), Some(false)] {
            assert!(!answer(name, said, true, false), "{name}: {said:?}");
        }
        assert_eq!(words(name, true, false, false), "the AMD speed plan's switch (AMD cards only)");
    }
}

/// Both ways a part asks ([`Switch`], [`switch`]) follow the card with what was read: a trial name
/// typed on is on on both makers, one left unset on an AMD card alone, one typed off on neither.
#[test]
fn both_ways_to_ask_follow_the_lists() {
    const TRIAL: &str = "CMAC_AMD_TILES_FIRST";
    let cases = [
        ("CMAC_AMD_REGISTRY_TEST_TRIAL_ON", Some(true), [true, true]),
        ("CMAC_AMD_REGISTRY_TEST_TRIAL_UNSET", None, [true, false]),
        ("CMAC_AMD_REGISTRY_TEST_TRIAL_OFF", Some(false), [false, false]),
    ];
    for (kept_as, said, on) in cases {
        let read = reads(TRIAL, said, false);
        let s = Switch::new(TRIAL);
        assert!(s.asked.set(read).is_ok());
        // (Under a name of this test's own: the list is the process's.)
        READ.lock().unwrap().push((kept_as, read));
        for (amd, on) in [true, false].into_iter().zip(on) {
            test_card(amd, || {
                assert_eq!(s.on(), on, "{said:?}, amd {amd}");
                assert_eq!(switch(kept_as), on, "{said:?}, amd {amd}");
            });
        }
    }
}

/// What may be on a list: a name of the plan's, in one list alone, that no translation reads (the
/// translator's switches stay AMD's, [`translator_on_for`]).
#[test]
fn the_nvidia_lists_hold_no_translator_switch() {
    use cmac_shader::emit::amd_speed as tr;
    let translator: Vec<&str> =
        cmac_shader::sources().iter().chain(cmac_shader::amd_sources()).chain(cmac_shader::amd_speed_sources()).copied().collect();
    assert!(translator.iter().any(|s| s.contains(tr::AMD_DEFAULT_ON[0])), "the look finds a translator switch");
    for name in NVIDIA_TRIAL.iter().chain(NVIDIA_DEFAULT_ON) {
        assert!(name.starts_with(PREFIX), "{name}");
        assert!(!cmac_shader::SWITCHES.contains(name), "{name}: a translation's key holds it");
        assert!(!translator.iter().any(|s| s.contains(name)), "{name}: the translator names it");
    }
    for name in NVIDIA_DEFAULT_ON {
        assert!(!NVIDIA_TRIAL.contains(name), "{name}: in one list");
    }
}
