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
