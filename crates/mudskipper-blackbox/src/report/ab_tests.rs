//! The A/B section over synthetic sessions (lane bb-ab, 2026-12-18).

use super::*;
use crate::schema::{StrId, ab_phase};
use crate::{Config, Pump, Recorder};
use std::path::Path;
use std::sync::Arc;

/// How the synthetic run tells its phases.
#[derive(Clone, Copy, PartialEq)]
enum Tell {
    Column,
    Events,
    Nothing,
}

/// 90 s of `MUD_AB=10,TEST_SW_X`, phase 0 all loading screens: the switch
/// on (odd phases) makes frames 10 ms instead of 20 ms and a lane column
/// count 7 instead of 1; the first second of each phase is a 100 ms hitch
/// (left out by the 2 s skip); a 60 ms frame mid-phase in phase 2.
fn session(dir: &Path, tell: Tell) -> Session {
    session_with(dir, tell, false)
}

/// [`session`], with a benchmark window marked from 40 s to 70 s of the
/// phases if `window` (`bench start x` after the frame at 40 s, `bench end
/// x` after the one at 70 s).
fn session_with(dir: &Path, tell: Tell, window: bool) -> Session {
    let mut cfg = Config::new("test-build");
    cfg.dir = dir.to_owned();
    cfg.ring_bytes = 32 << 20;
    cfg.switches = vec![("MUD_AB".into(), "10,TEST_SW_X".into())];
    let rec = Arc::new(Recorder::new(32 << 20));
    let mut pump = Pump::create(rec.clone(), cfg).unwrap();
    // (Phase 0 begins at the first present, the first frame record.)
    let t0 = 2_000;
    let (mut t, mut n, mut phase) = (t0, 0u64, u64::MAX);
    while t < t0 + 90_000_000 {
        let number = (t - t0) / 10_000_000;
        let bits = (number % 2) as u32;
        if number != phase {
            if tell == Tell::Events {
                let was = if number == 0 { 0 } else { (number - 1) % 2 };
                rec.event_raw(EventKind::AbPhase as u16, 0, StrId::NONE, [number, was, u64::from(bits), 10_000], Some("x"));
            }
            phase = number;
        }
        // Loading screens in phase 0 (flagged: left out of every side).
        if number == 0 {
            let mut f = FrameRec::ZERO;
            f.set(Col::Frame, n);
            f.set(Col::TimeUs, t);
            f.set(Col::FrameUs, 2_000);
            f.set(Col::Draws, 30);
            f.set(Col::Flags, crate::schema::flags::LOADING);
            if tell == Tell::Column {
                f.set(Col::AbPhase, ab_phase::pack(0, 0));
            }
            rec.frame(&f);
            if n % 1000 == 0 {
                pump.tick(&mut []).unwrap();
            }
            t += 2_000;
            n += 1;
            continue;
        }
        let into = t - t0 - number * 10_000_000;
        let us = if into < 1_000_000 && into % 200_000 == 0 {
            100_000
        } else if number == 2 && (5_000_000..5_020_000).contains(&into) {
            60_000
        } else if bits == 1 {
            10_000
        } else {
            20_000
        };
        let mut f = FrameRec::ZERO;
        f.set(Col::Frame, n);
        f.set(Col::TimeUs, t);
        f.set(Col::FrameUs, us);
        f.set(Col::CardUs, us / 2);
        f.set(Col::LineWorkUs, 3_000);
        f.set(Col::VramInUse, if bits == 1 { 9 << 30 } else { 8 << 30 });
        f.set(Col::RamPrivate, 6 << 30);
        f.set(Col::CpuC0, if bits == 1 { 7 } else { 1 });
        f.set(Col::MemC0, 5);
        f.set(Col::Draws, 8_000);
        // (The title's loading state misread for 3 s of phase 3: the frames
        // still draw as the world does.)
        if number == 3 && (4_000_000..7_000_000).contains(&into) {
            f.set(Col::Flags, crate::schema::flags::LOADING);
        }
        if tell == Tell::Column {
            f.set(Col::AbPhase, ab_phase::pack(number, bits));
        }
        rec.frame(&f);
        if window && t - t0 >= 40_000_000 && t - t0 - us < 40_000_000 {
            rec.mark("bench start x", 3);
        }
        if window && t - t0 >= 70_000_000 && t - t0 - us < 70_000_000 {
            rec.mark("bench end x", 3);
        }
        if n % 1000 == 0 {
            pump.tick(&mut []).unwrap();
        }
        t += us;
        n += 1;
    }
    pump.tick(&mut []).unwrap();
    Session::open(&pump.path()).unwrap()
}

#[test]
fn the_word_packs_and_unpacks() {
    assert_eq!(ab_phase::unpack(0), None);
    assert_eq!(ab_phase::unpack(ab_phase::pack(0, 0)), Some((0, 0)));
    assert_eq!(ab_phase::unpack(ab_phase::pack(41, 3)), Some((41, 3)));
    assert_eq!(parse("20, MUD_A ,MUD_B"), Some((20.0, vec!["MUD_A".into(), "MUD_B".into()])));
    assert_eq!(parse("20"), None);
    assert_eq!(label(&["MUD_A".into(), "MUD_B".into()], 2), "MUD_A off, MUD_B on");
}

/// The column, the events and the derived phases give the same table.
#[test]
fn phases_split_the_frames_from_every_source() {
    let mut tables = Vec::new();
    for (tell, source) in [(Tell::Column, Source::Column), (Tell::Events, Source::Events), (Tell::Nothing, Source::Derived)] {
        let dir = tempfile::tempdir().unwrap();
        let s = session(dir.path(), tell);
        let r = crate::report::build(&s);
        let ab = r.ab.clone().expect("A/B section");
        assert_eq!(ab.source, source);
        assert_eq!(ab.switches, vec!["TEST_SW_X".to_string()]);
        assert_eq!(ab.spec, "10,TEST_SW_X");
        // The title's loading state misread in phase 3 (world draws): still counted.
        assert_eq!(ab.world_loading, 3_000_000 / 10_000);
        assert_eq!(ab.sides.len(), 2);
        let (off, on) = (&ab.sides[0], &ab.sides[1]);
        assert_eq!((off.label.as_str(), on.label.as_str()), ("TEST_SW_X off", "TEST_SW_X on"));
        assert_eq!((off.phases, on.phases), (4, 4));
        // The first 2 s of each phase (the 100 ms frames) left out.
        assert!((off.p99_ms - 20.0).abs() < 1e-9 && (on.p99_ms - 10.0).abs() < 1e-9, "{} {}", off.p99_ms, on.p99_ms);
        assert!((on.mean_fps - 100.0).abs() < 0.5, "{}", on.mean_fps);
        assert!(off.mean_fps < 50.0 && off.mean_fps > 49.0, "{}", off.mean_fps);
        // About 8 s kept of each 10 s phase.
        assert!((on.seconds - 32.0).abs() < 0.2 && (off.seconds - 32.0).abs() < 0.2, "{} {}", on.seconds, off.seconds);
        assert_eq!((on.vram_median, off.vram_median), (9 << 30, 8 << 30));
        assert!((on.line_work_ms - 3.0).abs() < 1e-9);
        // The lane column that changed, not the one that did not.
        assert_eq!(ab.lanes.len(), 1);
        assert_eq!(ab.lanes[0].name, Col::CpuC0.name());
        assert_eq!(ab.lanes[0].pct(1).map(f64::round), Some(600.0));
        tables.push(md(&ab).replace(source.text(), ""));
        // Every output carries it.
        assert!(crate::report::md::summary(&r).contains("## A/B (MUD_AB=10,TEST_SW_X)"));
        assert!(crate::report::json::report(&r).contains("\"low1_fps\""));
        assert!(crate::report::html::page(&r).contains("<section id=\"ab\">"));
        let c = crate::report::compare::Compare::new(&r, &r);
        assert!(c.md().contains("### A: ") && c.json().contains("\"sides\"") && c.html().contains("id=\"ab-B\""));
    }
    assert_eq!(tables[0], tables[1]);
    assert_eq!(tables[0], tables[2]);
}

/// A hitch inside a kept window is counted on its side.
#[test]
fn hitches_go_to_their_side() {
    let dir = tempfile::tempdir().unwrap();
    let s = session(dir.path(), Tell::Column);
    let frame = s.frames().iter().find(|f| f.get(Col::FrameUs) == 60_000).unwrap().frame();
    let hitch = Hitch {
        frame,
        us: 0,
        frame_us: 60_000,
        baseline_us: 20_000,
        cause: crate::report::Cause::Card,
        confidence: 1.0,
        from: String::new(),
        why: String::new(),
    };
    let ab = build(&s, &[hitch]).unwrap();
    assert_eq!((ab.sides[0].hitches, ab.sides[1].hitches), (1, 0));
}

/// No `MUD_AB`: no section.
#[test]
fn no_ab_no_section() {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = Config::new("test-build");
    cfg.dir = dir.path().to_owned();
    let rec = Arc::new(Recorder::new(8 << 20));
    let mut pump = Pump::create(rec.clone(), cfg).unwrap();
    let mut f = FrameRec::ZERO;
    f.set(Col::FrameUs, 16_000);
    f.set(Col::TimeUs, 16_000);
    rec.frame(&f);
    pump.tick(&mut []).unwrap();
    let s = Session::open(&pump.path()).unwrap();
    assert!(build(&s, &[]).is_none());
    assert!(!crate::report::html::page(&crate::report::build(&s)).contains("href=\"#ab\""));
}

/// A real session's A/B section (`BB_AB_SESSION=<path to .bb>`; by hand:
/// `cargo test -p mudskipper-blackbox real_session_ab -- --ignored --nocapture`).
#[test]
#[ignore]
fn real_session_ab() {
    let Some(path) = std::env::var_os("BB_AB_SESSION") else { return };
    let s = crate::upgrade::open(Path::new(&path)).unwrap();
    let r = crate::report::build(&s);
    match &r.ab {
        Some(ab) => println!("{}", md(ab)),
        None => println!("no A/B phases"),
    }
}

/// Each switch on against off: its phases pooled, and the pairs of phases
/// (off then on, the same round) with their difference and its interval.
#[test]
fn a_switch_is_pooled_and_its_pairs_differ() {
    let dir = tempfile::tempdir().unwrap();
    let s = session(dir.path(), Tell::Column);
    let ab = build(&s, &[]).unwrap();
    // Phases 1..8 counted (phase 0 all loading screens).
    assert_eq!(ab.phase_stats.iter().map(|p| p.number).collect::<Vec<_>>(), (1..=8).collect::<Vec<_>>());
    assert_eq!(ab.effects.len(), 1);
    let e = &ab.effects[0];
    assert_eq!((e.switch.as_str(), e.bit), ("TEST_SW_X", 0));
    assert_eq!((e.on.phases, e.off.phases), (4, 4));
    assert!((e.on.mean_fps - 100.0).abs() < 0.5 && e.off.mean_fps < 50.0, "{} {}", e.on.mean_fps, e.off.mean_fps);
    // Pairs (2,3) (4,5) (6,7): phase 0 has no frames, phase 8 no partner.
    assert_eq!(e.pairs.iter().map(|p| (p.off_phase, p.on_phase)).collect::<Vec<_>>(), [(2, 3), (4, 5), (6, 7)]);
    assert_eq!(e.fps.n, 3);
    assert!(e.fps.mean > 49.0 && e.fps.clear(), "{:?}", e.fps);
    assert!(e.fps.lo <= e.fps.mean && e.fps.mean <= e.fps.hi);
    assert!((e.card_ms.mean + 5.0).abs() < 0.2, "{:?}", e.card_ms);
    assert!(e.line_work_ms.mean.abs() < 1e-9);
    let j = crate::report::json::report(&crate::report::build(&s));
    assert!(j.contains("\"effects\"") && j.contains("\"diff_fps\"") && j.contains("\"phase_stats\"") && j.contains("\"lo95\""));
    assert!(md(&ab).contains("Each switch on against off"));
    assert!(crate::report::html::page(&crate::report::build(&s)).contains("Each switch on against off"));
}

/// The interval: Student's t over the pairs; one pair has none.
#[test]
fn the_difference_has_a_95pct_interval() {
    let d = Diff::of(&[1.0, 2.0, 3.0]);
    assert_eq!((d.n, d.mean, d.sd), (3, 2.0, 1.0));
    // t(2) = 4.303: 2 ± 4.303 / sqrt(3).
    assert!((d.hi - (2.0 + 4.303 / 3f64.sqrt())).abs() < 1e-9 && !d.clear(), "2 ± 2.48 spans 0");
    assert!(Diff::of(&[1.9, 2.0, 2.1]).clear());
    assert!(!Diff::of(&[-1.0, 1.0, 0.5]).clear());
    let one = Diff::of(&[1.5]);
    assert!(one.lo.is_nan() && !one.clear());
    assert_eq!(Diff::of(&[]).n, 0);
    assert!(diff_text(&one).contains("1 pair"));
}

/// Two switches: switch 1's pairs are phases m and m + 2 with the same
/// switch 0 (a group token counts as one switch: its name is the token).
#[test]
fn pairs_keep_the_other_switches_the_same() {
    let mk = |number: u64, fps: f64| PhaseStats { number, stats: Side { bits: (number % 4) as u32, mean_fps: fps, ..Side::default() } };
    let ps: Vec<PhaseStats> = (0..8).map(|n| mk(n, 40.0 + n as f64)).collect();
    let p1 = pairs(&ps, 1);
    assert_eq!(p1.iter().map(|p| (p.off_phase, p.on_phase)).collect::<Vec<_>>(), [(0, 2), (1, 3), (4, 6), (5, 7)]);
    assert!(p1.iter().all(|p| (p.fps - 2.0).abs() < 1e-9));
    assert_eq!(pairs(&ps, 0).len(), 4);
    assert_eq!(parse("10,TEST_X+TEST_Y,TEST_Z"), Some((10.0, vec!["TEST_X+TEST_Y".into(), "TEST_Z".into()])));
    assert_eq!(label(&["TEST_X+TEST_Y".into()], 1), "TEST_X+TEST_Y on");
}

/// A benchmark window (`MUD_BENCH_RUN`'s marks) limits the frames: only the
/// phases inside it count, the warm-up left out.
#[test]
fn a_bench_window_limits_the_phases() {
    let dir = tempfile::tempdir().unwrap();
    let s = session_with(dir.path(), Tell::Column, true);
    let ab = build(&s, &[]).unwrap();
    assert!(ab.window.is_some_and(|(_, end)| end.is_some()), "{:?}", ab.window);
    assert_eq!(ab.phase_stats.iter().map(|p| p.number).collect::<Vec<_>>(), [4, 5, 6]);
    let e = &ab.effects[0];
    assert_eq!(e.pairs.iter().map(|p| (p.off_phase, p.on_phase)).collect::<Vec<_>>(), [(4, 5)]);
    assert!(crate::report::json::report(&crate::report::build(&s)).contains("\"after_frame\""));
}

/// Design D04: per side, the frames over 18.2 / 20.0 ms and the 0.1% low's
/// top class (the off side's 20 ms frames are over 18.2; its 60 ms frame
/// over 20; the on side's 10 ms frames neither).
#[test]
fn sides_tell_their_slow_frames() {
    let dir = tempfile::tempdir().unwrap();
    let s = session(dir.path(), Tell::Column);
    let ab = build(&s, &[]).unwrap();
    let (off, on) = (&ab.sides[0], &ab.sides[1]);
    assert!(off.over_18_2_pct > 99.0, "{}", off.over_18_2_pct);
    assert_eq!(on.over_18_2_pct, 0.0);
    assert!(off.over_20_pct > on.over_20_pct, "{} {}", off.over_20_pct, on.over_20_pct);
    assert!(off.low01_top_class.is_some());
    assert_eq!(on.low01_top_class, None);
    let rows = rows(&ab);
    assert!(rows.iter().any(|r| r.0 == "frames over 20.0 ms %"));
    assert!(rows.iter().any(|r| r.0 == "0.1% low top class" && r.1[1] == "-"));
    let j = json(&ab).pretty();
    assert!(j.contains("\"over_20_pct\": ") && j.contains("\"low01_top_class\": "));
}
