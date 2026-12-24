use super::*;

/// A reading of a world frame (5,000 draws) after `n` frames: the clocks
/// grow 4 ms idle, 3 ms preparing and 1 ms waiting a frame.
fn raw(n: u64) -> Raw {
    Raw {
        prepared_us: 3_000 * n,
        waited_us: 1_000 * n,
        idle_us: 4_000 * n,
        draws: 5_000 * n,
        dispatches: 200 * n,
        presents: n,
        pipelines_made: n / 100,
        vram_budget: 20 << 30,
        vram_in_use: 9 << 30,
        vram_shared: 1 << 30,
        ram_commit: 12 << 30,
        ram_working: 8 << 30,
        recording: false,
        menu: false,
        waits: [0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        card: [0; CARD_GAUGES],
        ds: storage::Totals::default(),
    }
}

/// The record from two readings: the changes, the gauges, the flags; a
/// counter emptied by the frame meter's line counts whole.
#[test]
fn the_record_takes_the_changes_and_the_gauges() {
    let mut f = Filler::default();
    let mut out = FrameRec::ZERO;
    f.fill(&raw(10), 16_000, &mut out);
    assert_eq!(out.get(Col::Frame), 1);
    assert_eq!(out.get(Col::CardUs), 16_000, "the first frame's changes are 0");
    f.fill(&raw(11), 16_000, &mut out);
    assert_eq!(out.get(Col::Frame), 2);
    assert_eq!(out.get(Col::FrameUs), 16_000);
    assert_eq!(out.get(Col::CardUs), 12_000);
    assert_eq!(out.get(Col::SubmitUs), 4_000);
    assert_eq!(out.get(Col::LineWorkUs), 3_000);
    assert_eq!(out.get(Col::WaitFenceUs), 1_000);
    assert_eq!(out.get(Col::Draws), 5_000);
    assert_eq!(out.get(Col::Presents), 1);
    assert_eq!(out.get(Col::VramInUse), 9 << 30);
    assert_eq!(out.get(Col::RamCommitLessCard), 3 << 30);
    assert_eq!(out.get(Col::Flags), 0);
    // The meter's line empties the clocks: 2 ms preparing since.
    let mut emptied = raw(0);
    emptied.prepared_us = 2_000;
    emptied.menu = true;
    emptied.recording = true;
    f.fill(&emptied, 16_000, &mut out);
    assert_eq!(out.get(Col::LineWorkUs), 2_000);
    assert_eq!(out.get(Col::Flags), flags::OUR_MENU | flags::RECORDING);
    // A long frame against the typical one is a hitch.
    f.fill(&raw(1), 80_000, &mut out);
    assert_ne!(out.get(Col::Flags) & flags::HITCH, 0);
}

/// A recorder of the test's own (not the process's black box, which the
/// host's frame meter feeds when other tests run it), fed 1,000 frames
/// through the adapter's record, marked as a benchmark window and written:
/// the session reads back and `mudskipper report`'s report of it has the
/// summary's and the bench window's numbers under the AMD engine's keys.
#[test]
fn a_session_written_through_the_adapter_reports_its_lows_and_times() {
    let dir = std::env::temp_dir().join(format!("cmac-bb-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut cfg = bb::Config::new("test");
    cfg.dir = dir.clone();
    cfg.sync = false;
    cfg.pc.extend(pc());
    let rec = std::sync::Arc::new(bb::Recorder::new(8 << 20));
    let mut pump = bb::Pump::create(rec.clone(), cfg).unwrap();
    let path = pump.path();
    rec.set_meta("engine", "cmac");
    rec.mark("bench start t1", 2);
    let mut s = State::new();
    // (A reading before the first frame, not recorded: every frame has its changes.)
    let mut scratch = FrameRec::ZERO;
    s.filler.fill(&raw(0), 0, &mut scratch);
    for n in 1..=1000u64 {
        // 990 frames of 16 ms, nine of 25 ms, one of 60 ms.
        let us = match n {
            500 => 60_000,
            _ if n % 100 == 0 => 25_000,
            _ => 16_000,
        };
        let mut r = raw(n);
        (r.card[1], r.card[TIMED]) = (4_000, 11_000);
        rec.frame(s.record(&r, us));
    }
    rec.mark("bench end t1", 2);
    rec.mark("F4", 1);
    pump.tick(&mut []).unwrap();
    drop(pump);

    let session = mudskipper_blackbox::upgrade::open(&path).unwrap();
    assert_eq!(session.frames().len(), 1000);
    assert_eq!(session.meta_value("engine"), Some("cmac"));
    assert!(session.header.pc.iter().any(|(k, _)| k == "os"), "{:?}", session.header.pc);
    let r = mudskipper_blackbox::report::build(&session);
    let sm = &r.summary;
    assert_eq!(sm.frames, 1000);
    assert_eq!((sm.over_18_2, sm.over_20, sm.over_50), (10, 10, 1));
    assert!((sm.mean_fps - 1e6 / 16_125.0).abs() < 1e-6, "{}", sm.mean_fps);
    assert!((sm.low1_fps - 40.0).abs() < 1e-6, "{}", sm.low1_fps);
    assert!((sm.low01_fps - 1e6 / 60_000.0).abs() < 1e-6, "{}", sm.low01_fps);
    // (Card: the frame less 4 ms idle.)
    let card_ms = 12.125;
    assert!((sm.card_mean_ms - card_ms).abs() < 1e-6, "{}", sm.card_mean_ms);
    let b = r.bench.as_ref().expect("the bench window");
    assert!(b.complete);
    assert_eq!(b.frames, 1000);
    // The card by pass (CMAC_CARD_TIMES), every frame measured.
    assert_eq!(b.pass_frames, 1000);
    assert!(b.passes.iter().any(|(n, ms)| *n == "gbuffer" && (ms - 4.0).abs() < 1e-6), "{:?}", b.passes);
    assert!((b.card_ms - card_ms).abs() < 1e-6, "{}", b.card_ms);
    assert!((b.line_ms - 3.0).abs() < 1e-6, "{}", b.line_ms);
    // The command's outputs: the page and the JSON, with the keys the test
    // scripts read.
    assert!(mudskipper_blackbox::report::html::page(&r).contains("<html"));
    let json = mudskipper_blackbox::report::json::report(&r);
    for key in ["\"summary\"", "\"low01_fps\"", "\"low1_fps\"", "\"mean_fps\"", "\"over_18_2\"", "\"over_20\"", "\"over_50\"", "\"card_mean_ms\"", "\"bench\"", "\"card_ms\"", "\"line_ms\"", "\"passes_ms\"", "\"max_fps\"", "\"high1_fps\"", "\"stutters\"", "\"stutters_per_min\"", "\"stutter_worst_ms\""] {
        assert!(json.contains(key), "{key} missing");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// The card by pass (`CMAC_CARD_TIMES`' window) goes into the AMD engine's
/// columns only while measured, and the bench window's `passes` fill in.
#[test]
fn the_card_by_pass_fills_the_columns_while_measured() {
    let mut f = Filler::default();
    let mut out = FrameRec::ZERO;
    f.fill(&raw(1), 16_000, &mut out);
    assert_eq!(out.get(Col::CardTimedUs), 0);
    let mut r = raw(2);
    r.card[1] = 4_000;
    r.card[TIMED] = 11_000;
    r.card[BETWEEN] = 500;
    f.fill(&r, 16_000, &mut out);
    assert_eq!(out.get(Col::CardGbufferUs), 4_000);
    assert_eq!(out.get(Col::CardTimedUs), 11_000);
    assert_eq!(out.get(Col::CardBetweenListsUs), 500);
}

/// A hitch frame carries the named waits that ended in it (781/782); a
/// frame that is no hitch, or a loading one, carries none.
#[test]
fn a_hitch_frame_carries_its_named_waits() {
    use mudskipper_blackbox::payload::unpack_u32x2;
    let named = ([[1, 30_000], [2, 5_000], [0, 0], [1, 1_000]], [30_000, crate::stall::Doing::CardWait as u64]);
    let mut rec = FrameRec::ZERO;
    rec.set(Col::FrameUs, 100_000);
    assert!(hitch_waits(&rec, &named).is_none());
    rec.set(Col::Flags, flags::HITCH);
    rec.set(Col::CardUs, 90_000);
    let [waits, more] = hitch_waits(&rec, &named).unwrap();
    assert_eq!(unpack_u32x2(waits[0]), [1, 30_000]);
    assert_eq!(unpack_u32x2(waits[1]), [2, 5_000]);
    assert_eq!(unpack_u32x2(more[0]), [4, 100_000]);
    assert_eq!(unpack_u32x2(more[1]), [30_000, crate::stall::Doing::CardWait as u64]);
    assert_eq!(unpack_u32x2(more[2]), [1, 1], "36 ms of 100 is a fifth or more");
    rec.set(Col::Flags, flags::HITCH | flags::LOADING);
    assert!(hitch_waits(&rec, &named).is_none());
    assert_eq!(crate::stall::NAMED_GROUPS.len(), waits.len());
}

/// A game frame of 80 ms or more is a worst frame with its cause; a
/// shorter or loading one is not.
#[test]
fn a_slow_game_frame_is_a_worst_frame_with_its_cause() {
    use mudskipper_blackbox::payload::unpack_u32x2;
    let mut rec = FrameRec::ZERO;
    rec.set(Col::FrameUs, 60_000);
    assert!(worst_frame(&rec, false).is_none());
    rec.set(Col::FrameUs, 100_000);
    rec.set(Col::CardUs, 90_000);
    rec.set(Col::SubmitUs, 10_000);
    let (aux, p) = worst_frame(&rec, false).unwrap();
    assert_eq!(aux >> 8, worst::Cause::Card as u16);
    assert_eq!(unpack_u32x2(p[0]), [100_000, 90_000]);
    assert_eq!(unpack_u32x2(p[1])[0], 90_000, "the gap: the frame less our present path");
    let (aux, _) = worst_frame(&rec, true).unwrap();
    assert_eq!(aux & worst::AUX_MENU, worst::AUX_MENU);
    rec.set(Col::Flags, flags::LOADING);
    assert!(worst_frame(&rec, false).is_none());
}
