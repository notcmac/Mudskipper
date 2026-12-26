//! Detector tests on synthetic sessions (2026-12-18).

use super::*;
use crate::schema::Col;
use crate::{Config, Pump, Recorder, Tick};
use std::sync::Arc;

const MB: u64 = 1 << 20;
const GB: u64 = 1 << 30;

#[derive(Clone, Copy)]
struct State {
    frame_us: u64,
    card_us: u64,
    budget: u64,
    in_use: u64,
    ours: u64,
    holes: u64,
    on_bus: u64,
    ram: u64,
    stall_us: u64,
}

fn healthy() -> State {
    State {
        frame_us: 26_300,
        card_us: 24_000,
        budget: 23_748 * MB,
        in_use: 16 * GB,
        ours: 9 * GB,
        holes: GB,
        on_bus: 0,
        ram: 12 * GB,
        stall_us: 0,
    }
}

/// Frames for `secs` seconds; `at(t_seconds)` gives the state.
fn frames(secs: f64, at: impl Fn(f64) -> State) -> Vec<FrameRec> {
    let mut out = Vec::new();
    let mut t = 0u64;
    let mut n = 0u64;
    while (t as f64) < secs * 1e6 {
        let s = at(t as f64 / 1e6);
        t += s.frame_us;
        n += 1;
        let mut f = FrameRec::ZERO;
        f.set(Col::Frame, n);
        f.set(Col::TimeUs, t);
        f.set(Col::FrameUs, s.frame_us);
        f.set(Col::CardUs, s.card_us);
        f.set(Col::VramBudget, s.budget);
        f.set(Col::VramInUse, s.in_use);
        f.set(Col::VramOurs, s.ours);
        f.set(Col::VramHoles, s.holes);
        f.set(Col::VramOnBus, s.on_bus);
        f.set(Col::RamPrivate, s.ram);
        f.set(Col::StallUs, s.stall_us);
        out.push(f);
    }
    out
}

/// The 2026-12-17 collapse: budget 23,748 → 20,091 MB at 120 s, 19.6 GB in
/// use at 125 s, 512-640 windows on the bus and 3.1 GB holes at 128 s, then
/// 38 → 7 fps for good from 130 s.
fn collapse(t: f64) -> State {
    let mut s = healthy();
    if t >= 120.0 {
        s.budget = 20_091 * MB;
    }
    if t >= 125.0 {
        s.in_use = 19_600 * MB;
        s.ours = 11 * GB;
    }
    if t >= 128.0 {
        s.on_bus = if t >= 135.0 { 640 } else { 512 };
        s.holes = 3_100 * MB;
    }
    if t >= 130.0 {
        s.frame_us = 143_000;
        s.card_us = 140_000;
    }
    s
}

fn event(id: u64, us: u64, kind: EventKind, p: [u64; 4]) -> EventRec {
    EventRec { id, us, frame: 0, kind: kind as u16, p, ..EventRec::default() }
}

fn of<'a>(v: &'a [Verdict], name: &str) -> Vec<&'a Verdict> {
    v.iter().filter(|x| x.detector == name).collect()
}

#[test]
fn the_collapse_chain_is_found_with_every_step() {
    let f = frames(300.0, collapse);
    let ev = vec![event(7, 120_000_000, EventKind::BudgetChange, [23_748 * MB, 20_091 * MB, 17 * GB, 0])];
    let all = run_frames(&f, &ev);
    let c = of(&all, "vram_collapse");
    assert_eq!(c.len(), 1, "{all:#?}");
    let v = c[0];
    assert_eq!(v.severity, Severity::Critical);
    assert_eq!(v.detector_id, 1);
    assert!(v.confidence >= 0.9, "{}", v.confidence);
    assert_eq!(v.events, vec![7]);
    let text: Vec<&str> = v.steps.iter().map(|s| s.text.as_str()).collect();
    assert!(text[0].contains("23748 → 20091 MB"), "{text:?}");
    assert!(text.iter().any(|t| t.contains("19600 MB")), "{text:?}");
    assert!(text.iter().any(|t| t.contains("640 at the peak")), "{text:?}");
    assert!(text.iter().any(|t| t.contains("3100 MB at the peak")), "{text:?}");
    assert!(text.last().unwrap().contains("38 → 7 fps"), "{text:?}");
    // In time order, starting at the budget drop.
    assert!(v.steps.windows(2).all(|w| w[0].us <= w[1].us));
    assert!((119_000_000..=121_000_000).contains(&v.us.0), "{:?}", v.us);
    assert!(v.what.contains("never came back"), "{}", v.what);
    for sw in ["MUD_BUDGET_FLOOR", "MUD_WINDOWS_BACK_SLOTS", "MUD_REPACK_UNSEEN"] {
        assert!(v.next.iter().any(|n| n.starts_with(sw) && n.contains("was on")), "{sw}: {:?}", v.next);
    }
    assert!(v.missing.is_empty(), "{:?}", v.missing);
    // The VRAM target verdict comes too (19.6 GB), split by owner.
    let t = of(&all, "memory_targets");
    assert_eq!(t.len(), 1);
    assert!(t[0].cause.contains("ours 11.00 GB"), "{}", t[0].cause);
    // No other programs' figures: the drop's cause is not asserted (B5).
    assert!(v.cause.contains("cause not seen") && !v.cause.contains("another program"), "{}", v.cause);
    assert!(v.what.contains("not like for like"), "{}", v.what);
}

#[test]
fn a_healthy_run_and_a_slowdown_without_memory_pressure_give_no_collapse() {
    let calm = |_| State { in_use: 10 * GB, ours: 6 * GB, ram: 8 * GB, ..healthy() };
    let mine = |v: &Verdict| matches!(v.detector, "vram_collapse" | "memory_targets" | "process_stall");
    assert!(!run_frames(&frames(300.0, calm), &[]).iter().any(mine));
    let slow = |t: f64| {
        let mut s = calm(t);
        if t > 150.0 {
            s.frame_us = 60_000;
            s.card_us = 58_000;
        }
        s
    };
    assert!(of(&run_frames(&frames(300.0, slow), &[]), "vram_collapse").is_empty());
}

#[test]
fn a_collapse_that_recovers_is_a_problem_and_says_when() {
    let f = frames(400.0, |t| if t >= 250.0 { State { in_use: 11 * GB, ..healthy() } } else { collapse(t) });
    let all = run_frames(&f, &[]);
    let c = of(&all, "vram_collapse");
    assert_eq!(c.len(), 1, "{all:#?}");
    assert_eq!(c[0].severity, Severity::Problem);
    assert!(c[0].what.contains("came back after"), "{}", c[0].what);
    assert!(c[0].steps.iter().any(|s| s.text.contains("back near the best minute")));
}

#[test]
fn switches_off_in_the_run_are_named() {
    let dir = tempfile::tempdir().unwrap();
    let rec = Arc::new(Recorder::new(16 << 20));
    let mut cfg = Config::new("test");
    cfg.dir = dir.path().to_owned();
    cfg.switches = vec![("MUD_WINDOWS_BACK_SLOTS".into(), "0".into())];
    let mut pump = Pump::create(rec.clone(), cfg).unwrap();
    for (i, f) in frames(300.0, collapse).iter().enumerate() {
        rec.frame(f);
        if i % 500 == 0 {
            pump.tick(&mut []).unwrap();
        }
    }
    pump.tick(&mut []).unwrap();
    let s = Session::open(&pump.path()).unwrap();
    let all = run_all(&s);
    let c = of(&all, "vram_collapse");
    assert_eq!(c.len(), 1);
    assert!(c[0].next.iter().any(|n| n.starts_with("MUD_WINDOWS_BACK_SLOTS was OFF")), "{:?}", c[0].next);
    assert!(c[0].next.iter().any(|n| n.starts_with("MUD_BUDGET_FLOOR was on")));
}

#[test]
fn memory_targets_by_owner() {
    let f = frames(200.0, |t| {
        let mut s = State { in_use: 10 * GB, ours: 7 * GB, ram: 12 * GB, ..healthy() };
        if (50.0..150.0).contains(&t) {
            s.in_use = 13 * GB;
            s.ours = 8 * GB;
            s.holes = 2 * GB;
        }
        if t >= 180.0 {
            s.ram = 17 * GB;
        }
        s
    });
    let all = run_frames(&f, &[]);
    let t = of(&all, "memory_targets");
    assert_eq!(t.len(), 2, "{all:#?}");
    let vram = t.iter().find(|v| v.key == "memory_targets:vram").unwrap();
    assert_eq!(vram.severity, Severity::Problem); // 100 s over
    assert!(vram.cause.contains("ours 8.00 GB (of which 2.00 GB holes"), "{}", vram.cause);
    assert!(vram.cause.contains("the rest 5.00 GB not noted by us"), "{}", vram.cause);
    let ram = t.iter().find(|v| v.key == "memory_targets:ram").unwrap();
    assert_eq!(ram.severity, Severity::Warning); // 20 s, 17 GB
    assert!(ram.what.contains("17.00 GB") && ram.what.contains("private working set (ram_commit_less_card not recorded)"), "{}", ram.what);
}

/// Schema 3: ours is the system's count less what nothing of ours notes,
/// the top owners at the peak named; RAM is commit less card (2026-12-18).
#[test]
fn memory_targets_name_the_top_owners_and_ram_commit_less_card() {
    let mut f = frames(120.0, |t| State { in_use: if t > 30.0 { 14 * GB } else { 10 * GB }, ram: 20 * GB, ..healthy() });
    for x in &mut f {
        x.set(Col::VramUnknown, 2 * GB);
        x.set(Col::VramOwnBlocks, 6 * GB);
        x.set(Col::VramOwnCopies, 3 * GB);
        x.set(Col::VramOwnRt, GB);
        x.set(Col::VramOwnTiles, GB / 2);
        x.set(Col::RamCommitLessCard, if x.time_us() > 100_000_000 { 17 * GB } else { 15 * GB });
    }
    let all = run_frames(&f, &[]);
    let vram = all.iter().find(|v| v.key == "memory_targets:vram").unwrap();
    assert!(vram.cause.contains("ours 12.00 GB"), "{}", vram.cause);
    assert!(vram.cause.contains("not noted by us 2.00 GB"), "{}", vram.cause);
    assert!(vram.cause.contains("texture blocks 6.00 GB, card-side copies 3.00 GB, unknown (driver"), "{}", vram.cause);
    assert!(!vram.cause.contains("tiles"), "top 3 only: {}", vram.cause);
    let ram = all.iter().find(|v| v.key == "memory_targets:ram").unwrap();
    assert!(ram.what.contains("private commit less the card's own memory") && ram.what.contains("17.00 GB"), "{}", ram.what);
    // A live schema-2 session without owners: not split.
    assert_eq!(memory::Ours::of(&f[..0], Some(2), false), memory::Ours::NotSplit);
    assert_eq!(memory::Ours::of(&f[..0], Some(2), true), memory::Ours::Total);
    assert_eq!(memory::Ours::of(&f, Some(2), false), memory::Ours::Split);
}

/// The collapse's cost like for like, and "another program" only with
/// evidence (2026-12-18).
#[test]
fn collapse_cost_like_for_like_and_other_programs_with_evidence() {
    let mut f = frames(300.0, collapse);
    for x in &mut f {
        let t = x.time_us();
        // Before 60 s a light scene (3,000 draws); then 6,000 draws, also
        // during the slow stretch; the others' memory rises at the drop.
        x.set(Col::Draws, if t < 60_000_000 { 3_000 } else { 6_000 });
        x.set(Col::VramOthers, if t >= 120_000_000 { 3 * GB } else { GB });
    }
    let all = run_frames(&f, &[]);
    let c = of(&all, "vram_collapse");
    assert_eq!(c.len(), 1, "{all:#?}");
    assert!(c[0].what.contains("Like for like") && c[0].what.contains("median 6000"), "{}", c[0].what);
    assert!(c[0].what.contains("the card's time 24.0 → 139.7 ms (+115.7 ms a frame)"), "{}", c[0].what);
    assert!(c[0].cause.contains("another program took card memory (other programs 1024 → 3072 MB)"), "{}", c[0].cause);
    let l = memory::like_for_like(&f, 130_000_000, 190_000_000).unwrap();
    assert!(l.base_frames > 1000, "{l:?}");
}

#[test]
fn stalls_from_events_and_frames() {
    // A 1.5 s stall told by an event (two gaps 0.5 s apart merge), a 0.3 s
    // one only in a frame's stall_us, and a 50 ms one that is no verdict.
    let f = frames(60.0, |t| {
        let mut s = healthy();
        if (30.0..30.03).contains(&t) {
            s.stall_us = 300_000;
            s.frame_us = 320_000;
        }
        if (45.0..45.03).contains(&t) {
            s.stall_us = 50_000;
        }
        s
    });
    let ev = vec![
        event(3, 10_000_000, EventKind::Stall, [1_000_000, 40, 0, 0]),
        event(4, 10_800_000, EventKind::Stall, [500_000, 38, 0, 0]),
    ];
    let all = run_frames(&f, &ev);
    let st = of(&all, "process_stall");
    assert_eq!(st.len(), 2, "{all:#?}");
    let big = st.iter().find(|v| v.events == vec![3, 4]).unwrap();
    assert_eq!(big.severity, Severity::Problem);
    assert!(big.title.contains("1.50 s"), "{}", big.title);
    assert!(big.what.contains("40 threads"), "{}", big.what);
    assert_eq!(big.us, (9_000_000, 10_800_000));
    let small = st.iter().find(|v| v.events.is_empty()).unwrap();
    assert_eq!(small.severity, Severity::Warning);
    assert!(small.missing.iter().any(|m| m.contains("no Stall event")));
    assert!(small.frames.0 > 0);
}

#[test]
fn a_stall_while_ram_climbs_blames_the_memory_burst() {
    let f = frames(40.0, |t| {
        let mut s = healthy();
        if t >= 18.0 {
            s.ram = 17 * GB;
        }
        s
    });
    let ev = vec![event(1, 20_000_000, EventKind::Stall, [2_000_000, 40, 0, 0])];
    let st = run_frames(&f, &ev).into_iter().find(|v| v.detector == "process_stall").unwrap();
    assert!(st.cause.starts_with("a burst of memory: the process's RAM grew from 12288 MB to 17408 MB"), "{}", st.cause);
    assert!(st.confidence >= 0.5);
    // RAM steady over the 16 GB target: not blamed on paging (2026-12-18).
    let f = frames(40.0, |_| State { ram: 19 * GB, ..healthy() });
    let st = run_frames(&f, &ev).into_iter().find(|v| v.detector == "process_stall").unwrap();
    assert!(!st.cause.contains("RAM grew"), "{}", st.cause);
}

#[test]
fn online_finds_the_collapse_once_and_records_a_verdict_event() {
    // Under ONLINE_REPEAT_US (300 s), so each finding is recorded once.
    let f = frames(290.0, collapse);
    let rec = Recorder::new(4 << 20);
    let mut hook = Online::new().into_hook();
    let mut sec = 0u64;
    let mut a = 0usize;
    while a < f.len() {
        sec += 1;
        let b = f.partition_point(|x| x.time_us() < sec * 1_000_000);
        hook(&Tick { now_us: sec * 1_000_000, frames: &f[a..b], events: &[], recorder: &rec });
        a = b;
    }
    let snap = rec.snapshot();
    let verdicts: Vec<_> = snap.events.iter().filter(|e| e.kind == EventKind::Verdict as u16).collect();
    let collapses: Vec<_> = verdicts.iter().filter(|e| e.p[0] == 1).collect();
    assert_eq!(collapses.len(), 1, "{:?}", collapses.iter().map(|e| snap.note(e.id)).collect::<Vec<_>>());
    assert_eq!(collapses[0].p[1], Severity::Critical as u64);
    assert!(snap.note(collapses[0].id).unwrap().contains("VRAM collapse"));
    // And the VRAM target, once.
    assert_eq!(verdicts.iter().filter(|e| e.p[0] == 2).count(), 1);
}

#[test]
fn online_keeps_a_30_s_window() {
    let mut o = Online::new();
    let f = frames(100.0, |_| healthy());
    o.feed(100_000_000, &f, &[]);
    let span = o.frames.back().unwrap().time_us() - o.frames.front().unwrap().time_us();
    assert!(span <= ONLINE_WINDOW_US, "{span}");
    assert!((100..=101).contains(&o.history.seconds().len()));
}

/// The real collapse drive (play-1797480485), imported by `import.rs` into
/// the black box folder; skipped where that file is not on this PC.
#[test]
fn the_imported_collapse_drive_gives_the_collapse_verdict() {
    let Some(base) = std::env::var_os("LOCALAPPDATA") else { return };
    let p = std::path::Path::new(&base).join("mudskipper/blackbox/imported/imported-play-1797480485.bb");
    if !p.exists() {
        eprintln!("skipped: {} not here", p.display());
        return;
    }
    let s = Session::open_parts(&[p]).unwrap();
    let all = run_all(&s);
    for v in all.iter().filter(|v| matches!(v.detector, "vram_collapse" | "memory_targets" | "process_stall")) {
        eprintln!("{}\n  what: {}\n  steps: {:#?}\n  next: {:?}\n  missing: {:?}", v.note(), v.what, v.steps, v.next, v.missing);
    }
    let c = of(&all, "vram_collapse");
    assert_eq!(c.len(), 1, "one collapse");
    let v = c[0];
    assert_eq!(v.severity, Severity::Critical);
    assert!(v.confidence >= 0.9);
    let text: Vec<&str> = v.steps.iter().map(|s| s.text.as_str()).collect();
    assert!(text.iter().any(|t| t.contains("budget fell") && t.contains("→ 20091 MB")), "{text:?}");
    assert!(text.iter().any(|t| t.contains("windows on the bus")), "{text:?}");
    assert!(text.iter().any(|t| t.contains("VRAM in use")), "{text:?}");
    assert!(text.last().unwrap().contains("→ 7 fps"), "{text:?}");
    assert!(!v.events.is_empty(), "budget change events cited");
}

/// The good drive of 2026-12-18 (play-1797556551: smooth to the player,
/// 44 fps median, a 1969 MB budget drop and 3 GB of holes but no
/// slowdown), imported like the collapse drive; skipped where not on this
/// PC. No collapse, RAM as the working set, no verdict from missing data.
#[test]
fn the_imported_good_drive_gives_no_collapse() {
    let Some(base) = std::env::var_os("LOCALAPPDATA") else { return };
    let p = std::path::Path::new(&base).join("mudskipper/blackbox/imported/imported-play-1797556551.bb");
    if !p.exists() {
        eprintln!("skipped: {} not here", p.display());
        return;
    }
    let s = Session::open_parts(&[p]).unwrap();
    // The report's list (run_all plus any online verdict events) agrees.
    let all = crate::report::build(&s).verdicts;
    assert!(of(&all, "vram_collapse").is_empty(), "{:#?}", of(&all, "vram_collapse"));
    assert!(all.iter().all(|v| v.severity < Severity::Critical));
    if s.meta_value("import.ram").is_some() {
        // Imported with the working set: ~19 GB at the peak, not the 38 GB commit.
        let ram = all.iter().find(|v| v.key == "memory_targets:ram").unwrap();
        assert!(ram.what.contains("private working set") && ram.what.contains("not RAM"), "{}", ram.what);
        let peak = view_ram_peak(&s);
        assert!((16 << 30..22 << 30).contains(&peak), "{peak}");
    }
    for v in &all {
        let text = format!("{} {} {} {:?}", v.title, v.what, v.cause, v.next);
        assert!(!text.contains("did not act"), "{text}");
        assert!(!text.contains("MUD_REUPLOAD_TRACE=1 "), "the trace was on: {text}");
        assert!(!text.contains("Check the vram_collapse verdict"), "{text}");
    }
}

fn view_ram_peak(s: &Session) -> u64 {
    s.frames().iter().map(|f| f.get(Col::RamPrivate)).max().unwrap_or(0)
}

/// Prints this module's verdicts on the combined drive (play-1797556551):
/// `cargo test -p mudskipper-blackbox detect::tests::print_combined -- --ignored --nocapture`.
#[test]
#[ignore]
fn print_combined_drive_verdicts() {
    let base = std::env::var_os("LOCALAPPDATA").unwrap();
    let p = std::path::Path::new(&base).join("mudskipper/blackbox/imported/imported-play-1797556551.bb");
    let s = Session::open_parts(&[p]).unwrap();
    for v in run_all(&s).iter().filter(|v| matches!(v.detector, "vram_collapse" | "memory_targets" | "process_stall")) {
        eprintln!("{}\n  what: {}\n  steps: {:?}", v.note(), v.what, v.steps.iter().map(|s| &s.text).collect::<Vec<_>>());
    }
}

/// Detector ids and names are unique (stored in Verdict events; the Stage 2
/// merge brought several lanes' detectors together, 2026-12-18).
#[test]
fn detector_ids_and_names_are_unique() {
    let mut ids: Vec<u16> = super::DETECTORS.iter().map(|d| d.id).collect();
    let mut names: Vec<&str> = super::DETECTORS.iter().map(|d| d.name).collect();
    ids.sort_unstable();
    names.sort_unstable();
    let n = super::DETECTORS.len();
    ids.dedup();
    names.dedup();
    assert_eq!((ids.len(), names.len()), (n, n));
}

/// The switches on by default since 2026-12-18 (`MUD_PRESENT_NO_WAIT`,
/// `MUD_UP_COPY_TRIM`, `MUD_RAM_TRIM`, `MUD_BUFFER_BLOCKS_AHEAD` 1): read
/// by the value in use the session noted (meta `settings.*`), else by the
/// variable; off or more blocks only where the run had them so.
#[test]
fn the_defaults_of_2026_12_18_are_read_by_the_value_in_use() {
    let dir = tempfile::tempdir().unwrap();
    let rec = Arc::new(Recorder::new(16 << 20));
    let mut cfg = Config::new("test");
    cfg.dir = dir.path().to_owned();
    cfg.switches = vec![
        ("MUD_PRESENT_NO_WAIT".into(), "0".into()),
        ("MUD_RAM_TRIM".into(), "off".into()),
        ("MUD_BUFFER_BLOCKS_AHEAD".into(), "4".into()),
    ];
    let mut pump = Pump::create(rec.clone(), cfg).unwrap();
    rec.set_meta("settings.up_copy_trim", "off");
    rec.set_meta("settings.ram_trim", "on");
    for f in &frames(5.0, |_| healthy()) {
        rec.frame(f);
    }
    pump.tick(&mut []).unwrap();
    let s = Session::open(&pump.path()).unwrap();
    let view = View { frames: s.frames(), events: s.events(), history: &[], source: Source::Session(&s), online: false };
    assert!(view.default_on_was_off("MUD_PRESENT_NO_WAIT", "present_no_wait"), "the variable, no meta");
    assert!(view.default_on_was_off("MUD_UP_COPY_TRIM", "up_copy_trim"), "the meta");
    assert!(!view.default_on_was_off("MUD_RAM_TRIM", "ram_trim"), "the meta goes before the variable");
    assert_eq!(mem_rest::blocks_ahead(&view), 4);
    let none = View { frames: &[], events: &[], history: &[], source: Source::None, online: false };
    assert!(!none.default_on_was_off("MUD_PRESENT_NO_WAIT", "present_no_wait"));
    assert_eq!(mem_rest::blocks_ahead(&none), 1);
}

/// Feeds `f` one second a tick into `o` and gives every fresh verdict's key, in order.
fn feed_secs(o: &mut Online, f: &[FrameRec]) -> Vec<String> {
    let (mut sec, mut a, mut keys) = (0u64, 0usize, Vec::new());
    while a < f.len() {
        sec += 1;
        let b = f.partition_point(|x| x.time_us() < sec * 1_000_000);
        keys.extend(o.feed(sec * 1_000_000, &f[a..b], &[]).into_iter().map(|v| v.key));
        a = b;
    }
    keys
}

/// sc-diagnostics-05: unset (every card but an AMD one that asks, and the default) the online
/// pass is today's: every tick, untimed, the same verdicts.
#[test]
fn the_online_pass_is_todays_unless_the_amd_engine_asks() {
    assert_eq!(online_speed(), OnlineSpeed::default(), "unset by default");
    assert!(online_due(0, Some(10), 10));
    assert!(online_due(5_000_000, None, 0));
    assert!(!online_due(5_000_000, Some(1_000_000), 5_999_999));
    assert!(online_due(5_000_000, Some(1_000_000), 6_000_000));
    let f = frames(60.0, collapse);
    let today = feed_secs(&mut Online::new(), &f);
    let mut plain = Online::with_speed(OnlineSpeed::default());
    assert_eq!(feed_secs(&mut plain, &f), today);
    assert_eq!(plain.cost(), OnlineCost::default(), "untimed: nothing counted");
    // Timed only: the same verdicts, every pass timed.
    let mut timed = Online::with_speed(OnlineSpeed { timer: true, every_us: 0 });
    assert_eq!(feed_secs(&mut timed, &f), today);
    let c = timed.cost();
    let n = c.ticks;
    assert!(n >= 60 && c.skipped == 0, "{c:?}");
    assert!(c.max_us >= c.mean_us());
    // Every 5 s: the same findings (by detector), four passes in five left for later.
    let mut slow = Online::with_speed(OnlineSpeed { timer: true, every_us: 5_000_000 });
    let spaced = feed_secs(&mut slow, &f);
    let names = |k: &[String]| {
        let mut n: Vec<String> = k.iter().map(|k| k.split(':').next().unwrap_or("").to_owned()).collect();
        n.sort();
        n.dedup();
        n
    };
    assert_eq!(names(&spaced), names(&today));
    assert_eq!(slow.cost().ticks, n.div_ceil(5));
    assert_eq!(slow.cost().ticks + slow.cost().skipped, n);
    // The global feeder's tally stays untouched by these (they carry their own speed).
    assert_eq!(take_online_cost(), OnlineCost::default());
}
