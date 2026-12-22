//! Cases (2026-12-18): window selection, case.md, queueing, throttling.

use super::*;
use std::sync::Arc;

/// A frame every 100 ms for `secs` seconds (16.6 ms each), frame numbers 1, 2 …
fn snap(secs: u64) -> Snapshot {
    let mut s = Snapshot::default();
    for i in 0..secs * 10 {
        let mut f = FrameRec::ZERO;
        f.set(Col::Frame, i + 1);
        f.set(Col::TimeUs, i * 100_000);
        f.set(Col::FrameUs, 16_600);
        f.set(Col::CardUs, 9_000);
        s.frames.push(f);
    }
    s.taken_us = secs * 1_000_000;
    s
}

fn event(id: u64, us: u64, kind: EventKind, p: [u64; 4]) -> EventRec {
    EventRec { id, us, frame: (us / 100_000) as u32 + 1, kind: kind as u16, p, ..EventRec::default() }
}

fn mark_at(n: u32, at_us: u64) -> Request {
    Request { n, at_us, frame: at_us / 100_000 + 1, trigger: Trigger::Mark { event: 0, label: "F4".into() } }
}

#[test]
fn the_window_runs_from_before_to_after_the_moment() {
    let mut s = snap(30);
    s.events.push(event(1, 4_900_000, EventKind::LateFind, [7, 0x1000, 0, 0]));
    s.events.push(event(2, 12_000_000, EventKind::LateFind, [7, 0x1000, 0, 0]));
    s.events.push(event(3, 20_000_000, EventKind::Mark, [1, 1, 0, 0]));
    s.events.push(event(4, 20_100_000, EventKind::LateFind, [7, 0x1000, 0, 0]));
    let cfg = CaseConfig::default();
    let w = window(&s, &mark_at(1, 15_000_000), &cfg);
    assert_eq!((w.from_us, w.to_us), (5_000_000, 20_000_001));
    assert_eq!(w.frames.first().unwrap().time_us(), 5_000_000);
    assert_eq!(w.frames.last().unwrap().time_us(), 20_000_000);
    assert_eq!(w.frames.len(), 151);
    assert_eq!(w.events.iter().map(|e| e.id).collect::<Vec<_>>(), vec![2, 3]);
    // Near the start: from 0.
    let w = window(&s, &mark_at(1, 3_000_000), &cfg);
    assert_eq!(w.from_us, 0);
}

#[test]
fn a_verdicts_window_reaches_back_to_its_first_frame() {
    let s = snap(60);
    let cfg = CaseConfig::default();
    let req = |first_frame| Request {
        n: 1,
        at_us: 40_000_000,
        frame: 401,
        trigger: Trigger::Verdict { event: 9, detector: 20, severity: Severity::Problem, first_frame },
    };
    // First frame at 25 s, 15 s before the moment: reaching back at most
    // `before` more (to 30 s), so the window starts at 20 s.
    assert_eq!(window(&s, &req(251), &cfg).from_us, 20_000_000);
    // Frame 301 (30 s): from 20 s.
    assert_eq!(window(&s, &req(301), &cfg).from_us, 20_000_000);
    // Frame 391 (39 s): from 29 s.
    assert_eq!(window(&s, &req(391), &cfg).from_us, 29_000_000);
    // A frame not held: the moment's own window.
    assert_eq!(window(&s, &req(99_999), &cfg).from_us, 30_000_000);
}

#[test]
fn notes_and_strings_go_with_their_events() {
    let mut s = snap(20);
    s.strings = vec![Arc::from("render lock"), Arc::from("other")];
    let mut e = event(5, 10_000_000, EventKind::LockHold, [30_000, 0, 0, 0]);
    e.text = 1;
    e.aux = crate::AUX_NOTE;
    s.events.push(e);
    s.notes.push((5, Arc::from("held at a.rs:1")));
    s.notes.push((99, Arc::from("not in the window")));
    let w = window(&s, &mark_at(1, 12_000_000), &CaseConfig::default());
    assert_eq!(w.note(5), Some("held at a.rs:1"));
    assert_eq!(w.notes.len(), 1);
    assert_eq!(w.strings.get(&1).map(String::as_str), Some("render lock"));
    assert_eq!(w.strings.len(), 1);
}

#[test]
fn case_md_says_what_is_wrong_first() {
    let mut s = snap(30);
    // A hitch at 14 s, texture trouble at slot 42.
    s.frames[140].set(Col::FrameUs, 95_000);
    s.frames[140].set(Col::CardUs, 90_000);
    s.events.push(event(1, 13_000_000, EventKind::Reupload, [42, 0xabc000, 1 << 20, 0]));
    s.events.push(event(2, 13_100_000, EventKind::ReuploadSettled, [42, 0xabc000, 1, 5]));
    s.events.push(event(3, 13_200_000, EventKind::LateFind, [9, 0x5000, 0, 0]));
    let cfg = CaseConfig::default();
    let req = mark_at(3, 15_000_000);
    let w = window(&s, &req, &cfg);
    let md = case_md("session-1", &req, &cfg, &w, &[], false);
    let first = md.lines().next().unwrap();
    // (What happened within 2 s of the mark, 2026-12-18.)
    assert_eq!(first, "# F4 at 00:00:15: 1 hitch (worst 95 ms, card work); 1 half-written uploads, 1 late finds");
    assert!(md.contains("Case 3 of session-1: F4 pressed"), "{md}");
    assert!(md.contains("## Verdicts\n\nNone found in the window."), "{md}");
    assert!(md.contains("| 141 | 00:00:14 | 95.0 | 16.6 | 90.0 | card work"), "{md}");
    // Half-written first.
    let tex = md.split("## Texture problems").nth(1).unwrap();
    let rows: Vec<&str> = tex.lines().filter(|l| l.starts_with("| 42") || l.starts_with("| 9 ")).collect();
    assert_eq!(rows, vec!["| 42 | 0xabc000 | 0 | 0 | 1 | 1 | 0 | 0 |", "| 9 | 0x5000 | 1 | 0 | 0 | 0 | 0 | 0 |"]);
    let kinds = md.split("## Events by kind").nth(1).unwrap();
    assert_eq!(kinds.lines().filter(|l| l.ends_with(": 1")).count(), 3, "{md}");

    // Nothing at the moment: the strongest verdict begun in the window
    // titles it; a run-long state never does (2026-12-18).
    let w = window(&snap(30), &req, &cfg);
    let mut v = Verdict::new(Severity::Problem, "The card ran out of memory");
    v.us = (12_000_000, 13_000_000);
    let mut steady = Verdict::new(Severity::Critical, "VRAM use went over the 12 GB target");
    steady.detector = "memory_targets";
    steady.us = (12_000_000, 13_000_000);
    let md = case_md("session-1", &req, &cfg, &w, &[steady.clone(), v], true);
    assert_eq!(md.lines().next().unwrap(), "# F4 at 00:00:15: The card ran out of memory");
    assert!(md.contains("cut short"), "{md}");
    assert_eq!(title(&req, &w, &[steady]), "F4 at 00:00:15");
    // An Info verdict is not what is wrong.
    let v = Verdict::new(Severity::Info, "fine");
    assert_eq!(title(&req, &w, &[v]), "F4 at 00:00:15");
}

#[test]
fn an_automatic_case_is_titled_by_its_verdict() {
    let mut s = snap(30);
    let mut e = event(7, 15_000_000, EventKind::Verdict, [10, 3, 90, 140]);
    e.aux = crate::AUX_NOTE;
    s.events.push(e);
    s.notes.push((7, Arc::from("[problem] process_stall: The game froze for 400 ms — likely: paging (90%) — frames 140-141")));
    let cfg = CaseConfig::default();
    let req = Request {
        n: 1,
        at_us: 15_000_000,
        frame: 151,
        trigger: Trigger::Verdict { event: 7, detector: 10, severity: Severity::Problem, first_frame: 140 },
    };
    let w = window(&s, &req, &cfg);
    let v = verdicts(&w);
    assert!(v.iter().any(|v| v.title == "The game froze for 400 ms"), "{v:?}");
    assert_eq!(title(&req, &w, &v), "The game froze for 400 ms (at 00:00:15)");
    assert_eq!(verdict_title("plain"), "plain");
}

#[test]
fn marks_queue_and_come_due_after_their_window() {
    let mut c = Cases::new(CaseConfig::default());
    assert_eq!(c.mark(1_000_000, 10, 1, "F4"), Some(1));
    // Another while the first waits: queued, not refused.
    assert_eq!(c.mark(2_000_000, 20, 2, "F4"), Some(2));
    assert_eq!(c.waiting(), 2);
    assert!(c.due(5_999_999).is_empty());
    let due = c.due(6_000_000);
    assert_eq!(due.iter().map(|r| r.n).collect::<Vec<_>>(), vec![1]);
    assert_eq!(c.due(7_000_000).iter().map(|r| r.n).collect::<Vec<_>>(), vec![2]);
    assert_eq!(c.waiting(), 0);
    // Bounded.
    for i in 0..MAX_PENDING as u64 + 3 {
        c.mark(10_000_000 + i, 0, 0, "F4");
    }
    assert_eq!(c.waiting(), MAX_PENDING);
    assert_eq!(c.dropped, 3);
    // The run's end takes the rest.
    assert_eq!(c.all().len(), MAX_PENDING);
}

#[test]
fn automatic_cases_are_throttled_and_need_a_problem() {
    let mut c = Cases::new(CaseConfig::default());
    let v = |id, us, sev| event(id, us, EventKind::Verdict, [20, sev, 80, 5]);
    assert_eq!(c.verdict(&v(1, 1_000_000, 2)), None, "a warning opens none");
    assert_eq!(c.verdict(&event(2, 1_000_000, EventKind::Stall, [0, 3, 0, 0])), None);
    assert_eq!(c.verdict(&v(3, 2_000_000, 3)), Some(1));
    assert_eq!(c.verdict(&v(4, 60_000_000, 4)), None, "within 2 minutes");
    assert_eq!(c.throttled, 1);
    // F4 is never throttled.
    assert_eq!(c.mark(61_000_000, 0, 0, "F4"), Some(2));
    assert_eq!(c.verdict(&v(5, 122_000_000, 3)), Some(3));
    let r = c.due(u64::MAX / 2);
    assert!(matches!(r[0].trigger, Trigger::Verdict { event: 3, severity: Severity::Problem, .. }));
    // Off.
    let mut off = Cases::new(CaseConfig::from_values(None, None, Some("0")));
    assert_eq!(off.verdict(&v(1, 1_000_000, 4)), None);
}

#[test]
fn switches_are_read_and_clamped() {
    let c = CaseConfig::from_values(Some("20"), Some("2.5"), None);
    assert_eq!((c.before_us, c.after_us, c.auto), (20_000_000, 2_500_000, true));
    let c = CaseConfig::from_values(Some("9999"), Some("-1"), Some("off"));
    assert_eq!((c.before_us, c.after_us, c.auto), (120_000_000, 0, false));
    assert_eq!(CaseConfig::from_values(Some("x"), None, Some("1")), CaseConfig::default());
}

#[test]
fn a_case_is_written_read_back_and_listed_by_the_report() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = snap(30);
    s.strings = vec![Arc::from("lock")];
    let mut e = event(1, 14_000_000, EventKind::LockHold, [25_000, 0, 0, 0]);
    e.text = 1;
    e.aux = crate::AUX_NOTE;
    s.events.push(e);
    s.notes.push((1, Arc::from("held at x.rs:2")));
    let mut base = Header::new("test-build", "session-123", 0, 1_700_000_000_000);
    base.switches.push(("MUD_X".into(), "1".into()));
    let root = cases_dir(dir.path(), "session-123");
    let cfg = CaseConfig::default();
    let w = write(&root, &base, &mark_at(1, 15_000_000), &cfg, &s, false).unwrap();
    assert_eq!(w.dir, root.join("case-1"));
    assert_eq!(w.title, "F4 at 00:00:15");
    let back = crate::Session::open(&w.dir.join("case.bb")).unwrap();
    assert_eq!(back.frames().len(), w.frames);
    assert_eq!(back.frames().len(), 151);
    assert_eq!(back.events().len(), 1);
    assert_eq!(back.note(1), Some("held at x.rs:2"));
    assert_eq!(back.string(StrId(1)), Some("lock"));
    assert_eq!(back.header.build, "test-build");
    assert_eq!(back.header.started_unix_ms, 1_700_000_000_000);
    assert_eq!(back.meta_value("case.of"), Some("session-123"));
    assert!(back.header.switches.contains(&("MUD_X".into(), "1".into())));
    let listed = crate::report::find_cases(dir.path(), "session-123");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].title, "F4 at 00:00:15");
}

#[test]
fn the_session_header_is_read_from_the_files_start() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("s.bb");
    let mut h = Header::new("b", "session-9", 0, 5);
    h.pc.push(("gpu".into(), "card".into()));
    let mut w = SessionWriter::create(&path, &h).unwrap();
    w.write_frames(&snap(2).frames).unwrap();
    w.flush().unwrap();
    drop(w);
    let back = read_header(&path).unwrap();
    assert_eq!(back.session, "session-9");
    assert_eq!(back.pc, h.pc);
}
