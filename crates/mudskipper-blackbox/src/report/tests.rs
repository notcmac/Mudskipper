//! The report over synthetic sessions (2026-12-18): numbers, the HTML's
//! structure (a snapshot of its skeleton), markdown, JSON and the comparison.

use super::*;
use crate::schema::{StrId, pack_fmt_w_h};
use crate::{Config, Pump, Recorder};
use std::sync::Arc;

const GIB: u64 = 1 << 30;

/// A 60 s run at 60 fps: hitches of three causes, a budget drop at 30 s,
/// texture trouble on two slots, two marks and a recorded verdict.
/// `slow` adds 2 ms to every frame (for the comparison).
fn session(dir: &Path, slow: u64, switches: &[(&str, &str)]) -> Session {
    let mut cfg = Config::new("test-build");
    cfg.dir = dir.to_owned();
    // (32 MiB: a quarter holds 4096 records of the schema's 190+ columns; at 24 MiB
    // the ring held 2048 once lanes appended past 191 columns.)
    cfg.ring_bytes = 32 << 20;
    cfg.switches = switches.iter().map(|(k, v)| ((*k).into(), (*v).into())).collect();
    cfg.pc = vec![("card".into(), "test card 24 GB".into())];
    let rec = Arc::new(Recorder::new(32 << 20));
    let mut pump = Pump::create(rec.clone(), cfg).unwrap();
    let mut t = 0u64;
    for n in 0..3600u64 {
        let mut f = FrameRec::ZERO;
        let mut us = 16_000 + slow * 1000 + n % 7 * 100;
        f.set(Col::CardUs, 12_000);
        match n {
            // The card took the frame.
            600 => {
                us = 60_000;
                f.set(Col::CardUs, 58_000);
            }
            // Pipelines compiled.
            1200 => {
                us = 80_000;
                f.set(Col::CompileUs, 60_000);
                f.set(Col::ShadersCompiled, 3);
            }
            // The process stalled.
            1800 => {
                us = 150_000;
                f.set(Col::StallUs, 130_000);
            }
            // A producer's hitch event names the cause.
            2400 => us = 55_000,
            _ => {}
        }
        t += us;
        f.set(Col::Frame, n);
        f.set(Col::TimeUs, t);
        f.set(Col::FrameUs, us);
        f.set(Col::VramBudget, if n < 1800 { 20 * GIB } else { 14 * GIB });
        f.set(Col::VramInUse, 10 * GIB + n * (1 << 20));
        f.set(Col::VramOurs, 4 * GIB);
        f.set(Col::VramHoles, if n < 1800 { 0 } else { GIB / 2 });
        f.set(Col::VramOnBus, if n < 1800 { 0 } else { 3 });
        f.set(Col::RamPrivate, 9 * GIB);
        rec.frame(&f);
        let ev = |kind: EventKind, p: [u64; 4]| rec.event_raw(kind as u16, 0, StrId::NONE, p, None);
        match n {
            100 => {
                ev(EventKind::Reupload, [17, 0x7ff6_1000_0000, 4 << 20, pack_fmt_w_h(71, 2048, 1024)]);
            }
            110 => {
                ev(EventKind::ReuploadSettled, [17, 0x7ff6_1000_0000, 1, 10]);
            }
            200..=204 => {
                ev(EventKind::LateFind, [42, 0x7ff6_2000_0000, 3, pack_fmt_w_h(28, 256, 256)]);
            }
            300 => {
                ev(EventKind::StandInBegin, [42, 0x7ff6_2000_0000, 1, 2]);
            }
            400 => {
                ev(EventKind::StandInEnd, [42, 0x7ff6_2000_0000, 100, 1_650_000]);
            }
            1799 => {
                ev(EventKind::BudgetChange, [20 * GIB, 14 * GIB, 11 * GIB, 0]);
            }
            2400 => {
                ev(EventKind::Hitch, [45_000, 16_000, Cause::Paging.code(), 70]);
            }
            900 => {
                rec.mark("magenta <flash>", 1);
            }
            3000 => {
                rec.mark("black block", 1);
            }
            3100 => {
                rec.event_raw(EventKind::Verdict as u16, 0, StrId::NONE, [999, 2, 60, 3100], Some("online: something odd"));
            }
            _ => {}
        }
    }
    pump.tick(&mut []).unwrap();
    Session::open(&pump.path()).unwrap()
}

#[test]
fn numbers_hitches_memory_and_textures() {
    let dir = tempfile::tempdir().unwrap();
    let s = session(dir.path(), 0, &[("TEST_SW_A", "1")]);
    let r = build(&s);
    assert_eq!(r.summary.frames, 3600);
    assert!(r.summary.mean_fps > 55.0 && r.summary.mean_fps < 62.0, "{}", r.summary.mean_fps);
    assert_eq!(r.summary.longest_ms, 150.0);
    assert_eq!(r.summary.longest_frame, 1800);
    // Four hitches, each with its cause.
    let causes: Vec<(u64, Cause)> = r.hitches.iter().map(|h| (h.frame, h.cause)).collect();
    assert_eq!(causes, vec![(600, Cause::Card), (1200, Cause::Compile), (1800, Cause::Stall), (2400, Cause::Paging)]);
    assert_eq!(r.hitches[3].from, "hitch event");
    assert_eq!(r.top_hitches(2).iter().map(|h| h.frame).collect::<Vec<_>>(), vec![1800, 1200]);
    // Memory: the budget's lowest, the peaks.
    assert_eq!(r.memory_peak.budget, 14 * GIB);
    assert_eq!(r.memory_peak.on_bus, 3);
    assert!(r.memory.len() <= MEMORY_POINTS && r.memory.len() > 100);
    assert!(r.timeline.len() <= TIMELINE_POINTS);
    // The timeline keeps the slowest frame of each slice.
    assert!(r.timeline.iter().any(|p| p.max_ms == 150.0));
    // Textures: the half-written upload first.
    assert_eq!(r.texture_total, 2);
    assert_eq!(r.textures[0].slot, 17);
    assert_eq!(r.textures[0].settled_differ, 1);
    assert_eq!(r.textures[0].fmt_w_h, Some((71, 2048, 1024)));
    assert_eq!(r.textures[1].late_finds, 5);
    assert_eq!(r.textures[1].fmt_w_h, Some((28, 256, 256)));
    assert_eq!(r.textures[1].stand_ins, 1);
    assert_eq!(r.textures[1].stand_in_max_us, 1_650_000);
    assert_eq!(r.marks.len(), 2);
    assert_eq!(r.marks[0].label, "magenta <flash>");
    assert_eq!(r.event_counts[0], ("late_find".to_owned(), 5));
    // The online verdict is kept (no offline detector has its id).
    assert!(r.verdicts.iter().any(|v| v.title == "online: something odd"));
    assert_eq!(r.switches, vec![("TEST_SW_A".to_owned(), "1".to_owned())]);
}

/// The page's skeleton: section ids and headings, charts, dots, rows.
fn skeleton(html: &str) -> String {
    let mut o = Vec::new();
    for part in html.split("<section").skip(1) {
        let id = part.split_once("id=\"").map_or("", |(_, r)| r.split('"').next().unwrap_or(""));
        let h2 = part.split_once("<h2>").map_or("", |(_, r)| r.split(['<', '(']).next().unwrap_or("")).trim();
        let body = part.split("</section>").next().unwrap_or("");
        o.push(format!(
            "{id}|{h2}|svg {}|dots {}|rows {}|empty {}",
            body.matches("<svg").count(),
            body.matches("class=\"dot").count(),
            body.matches("<tr").count(),
            body.matches("class=\"empty\"").count()
        ));
    }
    o.join("\n")
}

#[test]
fn html_is_one_self_contained_page() {
    let dir = tempfile::tempdir().unwrap();
    let s = session(dir.path(), 0, &[("TEST_SW_A", "1")]);
    let r = build(&s);
    let page = html::page(&r);
    assert!(page.starts_with("<!DOCTYPE html>"));
    assert!(page.trim_end().ends_with("</html>"));
    // Nothing from outside.
    for bad in ["http://", "https://", "<link", "src=\"http", "@import"] {
        assert!(!page.contains(bad), "{bad}");
    }
    assert!(page.contains("prefers-color-scheme:dark"));
    // Verdicts come before the frame-time section.
    assert!(page.find("id=\"verdicts\"").unwrap() < page.find("id=\"frames\"").unwrap());
    // Escaped labels, links to marks.
    assert!(page.contains("magenta &lt;flash&gt;"));
    assert!(page.contains("href=\"#mark-1\""));
    assert!(page.contains("id=\"mark-2\""));
    assert!(page.contains("TEST_SW_A=1"));
    let want = "\
verdicts|Verdicts|svg 0|dots 0|rows 0|empty 0
frames|Frame time|svg 2|dots 4|rows 22|empty 0
lows|Lows by class|svg 0|dots 0|rows 4|empty 0
hitches|Top hitches|svg 0|dots 0|rows 5|empty 0
memory|Memory|svg 2|dots 0|rows 61|empty 0
targets|Targets|svg 0|dots 0|rows 8|empty 0
textures|Texture problems|svg 0|dots 0|rows 3|empty 0
events|Events by kind|svg 0|dots 0|rows 10|empty 0
marks|Marks|svg 0|dots 0|rows 3|empty 0
cases|Cases|svg 0|dots 0|rows 0|empty 1
worst|Worst frames|svg 0|dots 0|rows 21|empty 0
run|Run details|svg 0|dots 0|rows 1|empty 0";
    assert_eq!(skeleton(&page), want, "\n{}", skeleton(&page));
    assert!(page.len() < 1 << 20, "{} bytes", page.len());
}

#[test]
fn an_empty_session_still_makes_a_page() {
    let r = build(&Session::default());
    let page = html::page(&r);
    assert!(page.contains("No frames recorded."));
    assert!(page.contains("No detector found a problem"));
    assert!(md::summary(&r).contains("No detector found a problem"));
    assert!(json::report(&r).starts_with('{'));
}

#[test]
fn markdown_and_json() {
    let dir = tempfile::tempdir().unwrap();
    let s = session(dir.path(), 0, &[]);
    let r = build(&s);
    let m = md::summary(&r);
    for want in ["# Black box report", "## Verdicts", "## Frames", "Hitch causes:", "process stall 1", "## Memory (peaks)", "## Texture problems (2 slot/address pairs", "mark 1 at frame 900", "Card: test card 24 GB"] {
        assert!(m.contains(want), "{want}\n{m}");
    }
    let j = json::report(&r);
    assert!(j.starts_with("{\n  \"session\": "));
    for want in ["\"low1_fps\": ", "\"hitch_causes\": {", "\"stall\": 1", "\"address\": \"0x7ff610000000\"", "\"label\": \"magenta <flash>\"", "\"late_find\": 5"] {
        assert!(j.contains(want), "{want}");
    }
    // Balanced (strings hold no braces here).
    assert_eq!(j.matches('{').count(), j.matches('}').count());
    assert_eq!(j.matches('[').count(), j.matches(']').count());
    assert_eq!(json::J::s("a\"b\\c\n\u{1}").pretty(), "\"a\\\"b\\\\c\\n\\u0001\"\n");
}

#[test]
fn comparison() {
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let a = build(&session(dir_a.path(), 0, &[("TEST_SW_A", "1")]));
    let b = build(&session(dir_b.path(), 2, &[("TEST_SW_A", "2"), ("TEST_SW_B", "1")]));
    let c = compare::Compare::new(&a, &b);
    let fps = c.rows.iter().find(|r| r.name == "mean fps").unwrap();
    assert!(fps.b < fps.a);
    assert_eq!(fps.verdict(), -1);
    let frames = c.rows.iter().find(|r| r.name == "frames").unwrap();
    assert_eq!(frames.verdict(), 0);
    assert_eq!(
        compare::switch_diff(&a, &b),
        vec![("TEST_SW_A".to_owned(), "1".to_owned(), "2".to_owned()), ("TEST_SW_B".to_owned(), "-".to_owned(), "1".to_owned())]
    );
    let page = c.html();
    assert!(page.starts_with("<!DOCTYPE html>") && !page.contains("https://"));
    assert_eq!(page.matches("<svg").count(), 2);
    assert!(page.contains("worse"));
    let m = c.md();
    assert!(m.contains("| mean fps |") && m.contains("TEST_SW_A: 1 → 2"));
    let j = c.json();
    assert!(j.contains("\"b_is\": \"worse\""));
}

/// 2026-12-27 (the next plan's risk-10): every flight verdict carries the card driver the header
/// recorded, and a comparison across two drivers says so.
#[test]
fn verdicts_carry_the_driver_stamp() {
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let mut a = build(&session(dir_a.path(), 0, &[]));
    let mut b = build(&session(dir_b.path(), 2, &[]));
    // (No driver recorded: said so, nothing differs.)
    assert_eq!((a.driver(), a.driver_text()), (None, "not recorded"));
    let c = compare::Compare::new(&a, &b);
    assert!(!c.drivers_differ() && c.drivers_line().is_none());
    assert!(c.md().contains("(build test-build, driver not recorded, "));
    // The engine's header: `gpu` and `driver` (cmac-gpu blackbox.rs `pc`).
    a.pc = vec![("gpu".into(), "AMD Radeon RX 7900 XTX".into()), ("driver".into(), "32.0.21001.9024".into())];
    b.pc = a.pc.clone();
    assert_eq!(a.card(), Some("AMD Radeon RX 7900 XTX"));
    assert_eq!(a.driver(), Some("32.0.21001.9024"));
    assert!(md::summary(&a).contains("Card: AMD Radeon RX 7900 XTX · driver 32.0.21001.9024"));
    let c = compare::Compare::new(&a, &b);
    assert!(!c.drivers_differ());
    assert!(c.json().contains("\"driver\": \"32.0.21001.9024\"") && c.json().contains("\"drivers_differ\": false"));
    // Another driver on B: the line, in every form; the numbers are still judged.
    b.pc[1].1 = "32.0.21013.1000".into();
    let c = compare::Compare::new(&a, &b);
    assert!(c.drivers_differ());
    let line = c.drivers_line().unwrap();
    assert!(line.contains("32.0.21001.9024 in A, 32.0.21013.1000 in B"), "{line}");
    assert!(c.md().contains(&line) && c.json().contains("\"drivers_differ\": true"));
    assert!(c.html().contains("32.0.21013.1000 in B"));
    assert!(c.matched.comparable());
    // A header with only the old `card` key still names the card.
    let dir_c = tempfile::tempdir().unwrap();
    let only = build(&session(dir_c.path(), 0, &[]));
    assert_eq!(only.card(), Some("test card 24 GB"));
}

#[test]
fn write_latest_writes_the_page_next_to_the_session() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(write_latest_in(dir.path()).unwrap(), None);
    let s = session(dir.path(), 0, &[]);
    let out = write_latest_in(dir.path()).unwrap().unwrap();
    assert_eq!(out, dir.path().join(format!("{}.html", s.header.session)));
    assert!(std::fs::read_to_string(&out).unwrap().contains("Black box report"));
}

/// 2026-12-31: a session over the limit, all its parts together, is not read back at the end of its
/// run nor at the next start; the error says how to make its page. One at the limit is.
#[test]
fn a_session_too_large_is_left_without_a_page() {
    let dir = tempfile::tempdir().unwrap();
    let s = session(dir.path(), 0, &[]);
    let (first, name) = (&s.parts[0], &s.header.session);
    let rest = |len| std::fs::File::create(dir.path().join(format!("{name}.p7.bb"))).unwrap().set_len(len).unwrap();
    // (Another session's, an older one, and no part of one.)
    for other in ["session-1.bb".to_owned(), format!("{name}.json")] {
        let file = std::fs::File::create(dir.path().join(other)).unwrap();
        file.set_len(MISSING_MOST_BYTES).unwrap();
        file.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000)).unwrap();
    }
    rest(MISSING_MOST_BYTES - std::fs::metadata(first).unwrap().len());
    small_enough(first).unwrap();
    rest(MISSING_MOST_BYTES);
    for refused in [write_latest_in(dir.path()), write_missing(dir.path(), None)] {
        let said = refused.unwrap_err().to_string();
        assert!(said.contains("over 64 MB: `mudskipper report session-") && said.contains(".bb` writes its report"), "{said}");
    }
    assert!(!dir.path().join(format!("{name}.html")).exists());
    std::fs::remove_file(dir.path().join(format!("{name}.p7.bb"))).unwrap();
    assert!(write_latest_in(dir.path()).unwrap().is_some());
}

#[test]
fn helpers() {
    assert_eq!(utc(0), "unknown");
    assert_eq!(utc(1_797_556_551_000), "2026-12-18 01:15:51 UTC");
    assert_eq!(clock(75.0), "01:15");
    assert_eq!(clock(3725.0), "1:02:05");
    assert_eq!(html::ticks(47.0, 5), vec![0.0, 10.0, 20.0, 30.0, 40.0, 50.0]);
    assert_eq!(html::base64(b"Man"), "TWFu");
    assert_eq!(html::base64(b"Ma"), "TWE=");
    assert_eq!(html::base64(b"M"), "TQ==");
    let mut f = FrameRec::ZERO;
    f.set(Col::FrameUs, 100_000);
    f.set(Col::StallUs, 80_000);
    assert_eq!(Cause::guess(&f, 16_000).0, Cause::Stall);
    f.set(Col::StallUs, 0);
    assert_eq!(Cause::guess(&f, 16_000).0, Cause::Unknown);
    f.set(Col::CardUs, 95_000);
    assert_eq!(Cause::guess(&f, 16_000).0, Cause::Card);
}

/// Reports on the sessions the importer wrote from real run logs, if any
/// (`cargo test -p mudskipper-blackbox --lib real_imported -- --ignored --nocapture`).
#[test]
#[ignore]
fn real_imported_sessions_render() {
    let dir = crate::import::imported_dir();
    let Ok(rd) = std::fs::read_dir(&dir) else { return };
    let out = std::env::var_os("BB_REPORT_OUT").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    for e in rd.flatten() {
        let p = e.path();
        if p.extension().is_none_or(|x| x != "bb") {
            continue;
        }
        let t = std::time::Instant::now();
        let s = Session::open(&p).unwrap();
        let r = build(&s);
        let page = html::page(&r);
        let name = p.file_stem().unwrap().to_string_lossy().into_owned();
        std::fs::write(out.join(format!("{name}.html")), &page).unwrap();
        std::fs::write(out.join(format!("{name}.md")), md::summary(&r)).unwrap();
        std::fs::write(out.join(format!("{name}.json")), json::report(&r)).unwrap();
        println!("{name}: {} frames, {} events, {} verdicts, {} hitches, {} textures, {} KB html, {:?}", s.frames().len(), s.events().len(), r.verdicts.len(), r.hitches.len(), r.texture_total, page.len() / 1024, t.elapsed());
        println!("{}", skeleton(&page));
        assert!(page.ends_with("</html>\n") && !page.contains("https://"));
    }
}

/// The report of a real session (`BB_REPORT_SESSION=<session.bb>`, a test
/// tool's variable): written beside it as `<session>.html` / `.md`, the
/// verdicts printed (2026-12-18). Skipped when not set.
#[test]
#[ignore]
fn real_session_report() {
    let Some(path) = std::env::var_os("BB_REPORT_SESSION") else { return };
    let path = std::path::PathBuf::from(path);
    let s = crate::Session::open(&path).unwrap();
    let r = build(&s);
    std::fs::write(default_out(&r, "html"), html::page(&r)).unwrap();
    let md = md::summary(&r);
    std::fs::write(default_out(&r, "md"), &md).unwrap();
    println!("{}", md.split("## Frames").next().unwrap_or_default());
    println!("{}", md.split("## Frames").nth(1).unwrap_or_default().lines().take(6).collect::<Vec<_>>().join("\n"));
}

/// Schema 3 (2026-12-18): ours split with the top owners at the peak, RAM
/// as commit less card, the targets table, the 70 fps and 11/15 GB lines,
/// columns with no source, lane event codes, programs named by hash.
#[test]
fn schema_3_memory_targets_lanes_and_names() {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = Config::new("test-build");
    cfg.dir = dir.path().to_owned();
    let rec = Arc::new(Recorder::new(8 << 20));
    let mut pump = Pump::create(rec.clone(), cfg).unwrap();
    let name = rec.intern("gbuffer_ps");
    for n in 0..600u64 {
        let mut f = FrameRec::ZERO;
        f.set(Col::Frame, n);
        f.set(Col::TimeUs, (n + 1) * 12_000);
        f.set(Col::FrameUs, 12_000);
        f.set(Col::VramBudget, 20 * GIB);
        f.set(Col::VramInUse, if n == 300 { 13 * GIB } else { 10 * GIB });
        f.set(Col::VramUnknown, 2 * GIB);
        f.set(Col::VramOurs, if n == 300 { 11 * GIB } else { 8 * GIB });
        f.set(Col::VramOwnBlocks, if n == 300 { 7 * GIB } else { 5 * GIB });
        f.set(Col::VramOwnCopies, 3 * GIB);
        f.set(Col::VramOwnTiles, GIB / 4);
        f.set(Col::RamPrivate, 30 * GIB);
        f.set(Col::RamCommitLessCard, 15 * GIB);
        rec.frame(&f);
        if n == 10 {
            rec.event_raw(105, 0, StrId::NONE, [1, 2, 3, 4], None);
            // The name once, then the same program by hash only.
            rec.event_raw(EventKind::ReadTooEarly as u16, 2, name, [0x10, 0x20, 0, 0xabc], None);
            rec.event_raw(EventKind::ReadTooEarly as u16, 2, StrId::NONE, [0x10, 0x20, 0, 0xabc], None);
        }
    }
    pump.tick(&mut []).unwrap();
    let s = Session::open(&pump.path()).unwrap();
    let r = build(&s);
    assert_eq!(r.ours, Some(detect::memory::Ours::Split));
    assert_eq!(r.owners_at_peak[0], ("texture blocks".to_owned(), 7 * GIB));
    assert_eq!(r.owners_at_peak.len(), 3);
    assert!(r.ram_commit_less_card);
    let t: Vec<(&str, &str)> = r.targets.iter().map(|t| (t.name.as_str(), t.verdict())).collect();
    assert_eq!(t[0], ("VRAM in use, peak", "FAIL"));
    assert_eq!(t[1], ("VRAM in use, steady (median)", "pass"));
    assert_eq!(t[2], ("VRAM in use, peak (hard line)", "pass"));
    assert_eq!(t[3], ("RAM, peak (private commit less the card's)", "pass"));
    assert_eq!(t[4].1, "pass"); // 83 fps
    assert!(r.no_source.iter().any(|c| c == "levels_short"), "{:?}", r.no_source);
    assert!(!r.no_source.iter().any(|c| c == "bus_window_read_bytes"), "wired by the memory lane (4a P2): {:?}", r.no_source);
    assert!(r.event_counts.iter().any(|(k, _)| k == "lane cars / stale data code 105"), "{:?}", r.event_counts);
    let early = r.verdicts.iter().find(|v| v.detector == "stale_gpu_data").unwrap();
    assert!(early.what.contains("gbuffer_ps (2x)"), "{}", early.what);
    let m = md::summary(&r);
    for want in ["## Targets", "| VRAM in use, peak | ≤ 12 GB | 13.00 GB | FAIL |", "largest at the peak: texture blocks 7.00 GB, card-side copies 3.00 GB, unknown", "RAM 15.00 GB (private commit less the card's)", "No source yet"] {
        assert!(m.contains(want), "{want}\n{m}");
    }
    let page = html::page(&r);
    for want in ["70 fps target", "VRAM steady 11 GB", "VRAM line 15 GB", "<h3>No source yet</h3>"] {
        assert!(page.contains(want), "{want}");
    }
    let j = json::report(&r);
    for want in ["\"ours\": \"split\"", "\"ram_source\": \"ram_commit_less_card\"", "\"pass\": false", "\"no_source\": ["] {
        assert!(j.contains(want), "{want}");
    }
}

/// A killed run's report is written at the next start (2026-12-18).
#[test]
fn the_newest_session_without_a_report_gets_one() {
    let dir = tempfile::tempdir().unwrap();
    let s = session(dir.path(), 0, &[]);
    let made = s.parts[0].clone();
    for name in ["session-100.bb", "session-200.bb", "session-300.bb"] {
        std::fs::copy(&made, dir.path().join(name)).unwrap();
    }
    std::fs::remove_file(&made).unwrap();
    // This run is session-300: the one before it, session-200, has no page.
    let page = write_missing(dir.path(), Some("session-300")).unwrap().unwrap();
    assert_eq!(page.file_name().unwrap(), "session-200.html");
    assert!(write_missing(dir.path(), Some("session-300")).unwrap().is_none(), "written once");
    assert!(!dir.path().join("session-100.html").exists(), "only the newest");
}

/// A bare session file name (the current folder) opens (2026-12-18: "path
/// not found" from read_dir("")).
#[test]
fn a_bare_file_name_opens() {
    let dir = tempfile::tempdir().unwrap();
    let s = session(dir.path(), 0, &[]);
    let name = s.parts[0].file_name().unwrap().to_owned();
    let back = std::env::current_dir().unwrap();
    std::env::set_current_dir(dir.path()).unwrap();
    let opened = crate::Session::open(Path::new(&name));
    std::env::set_current_dir(back).unwrap();
    assert_eq!(opened.unwrap().frames().len(), s.frames().len());
}

/// Lane v154-lows: the numbers of every run (0.1% low, 1% low,
/// mean, highest, stutters, hitches of 50 ms or more, frames over 18.2 and
/// 20.0 ms) from a session, in the summary, the JSON, the markdown and the
/// page.
#[test]
fn the_users_numbers_from_a_session() {
    let dir = tempfile::tempdir().unwrap();
    let s = session(dir.path(), 0, &[]);
    let r = build(&s);
    let x = &r.summary;
    // 3,600 frames of 16.0-16.6 ms and four of 55-150 ms.
    assert!((x.low01_fps - 1e6 / 55_000.0).abs() < 1e-9, "{}", x.low01_fps);
    assert!((x.low1_fps - 1e6 / 16_600.0).abs() < 1e-9, "{}", x.low1_fps);
    assert!((x.mean_fps - 61.06).abs() < 0.01, "{}", x.mean_fps);
    assert!((x.max_fps - 62.5).abs() < 1e-9 && (x.high1_fps - 62.5).abs() < 1e-9);
    assert_eq!(x.feel.stutters, 4);
    assert_eq!(x.feel.stutter_worst_ms, 150.0);
    assert_eq!((x.over_50, x.over_18_2, x.over_20), (4, 4, 4));
    let j = json::report(&r);
    for want in [
        "\"low01_fps\": 18.18",
        "\"low1_fps\": 60.24",
        "\"mean_fps\": ",
        "\"max_fps\": 62.5",
        "\"high1_fps\": 62.5",
        "\"stutters\": 4",
        "\"stutters_per_min\": ",
        "\"stutter_worst_ms\": 150",
        "\"over_50\": 4",
        "\"over_18_2\": 4",
        "\"over_20\": 4",
        "\"over_18_2_pct\": ",
        "\"over_20_pct\": ",
    ] {
        assert!(j.contains(want), "{want}");
    }
    let line = "0.1% low 18.2 fps · 1% low 60.2 · mean ";
    assert!(md::summary(&r).contains(line), "{}", md::summary(&r));
    assert!(html::page(&r).contains(line));
    assert!(x.user_numbers().ends_with("· 4 stutters · 4 hitches (frames of 50 ms or more) · 4 frames over 18.2 ms (0.11%) · 4 over 20.0 ms (0.11%)"), "{}", x.user_numbers());

    // Frames between the lines: 18.2 is not over 18.2, 19 is; 20.0 is not
    // over 20.0, 21 is; 50.0 is a hitch.
    let mut v: Vec<FrameRec> = (0..1000u64)
        .map(|n| {
            let mut f = FrameRec::ZERO;
            f.set(Col::Frame, n);
            f.set(Col::FrameUs, if n % 2 == 0 { 8_000 } else { 10_000 });
            f
        })
        .collect();
    for (n, us) in [(100, 18_200), (200, 19_000), (300, 20_000), (400, 21_000), (500, 50_000)] {
        v[n].set(Col::FrameUs, us);
    }
    let s = summary(&v, 0);
    assert_eq!((s.over_18_2, s.over_20, s.over_50), (4, 2, 1));
    assert!((s.max_fps - 125.0).abs() < 1e-9 && (s.high1_fps - 125.0).abs() < 1e-9);
    assert_eq!(s.feel.stutters, 5, "every one is twice its 9 ms neighbours and 8 ms over");
}

/// Lane m-report (2026-12-22): our menu's frames are left out of the rates,
/// lows and hitches and counted apart; the M-1 set is filled.
#[test]
fn menu_frames_are_left_out_and_listed_apart() {
    let mut v: Vec<FrameRec> = (0..2000u64)
        .map(|n| {
            let mut f = FrameRec::ZERO;
            f.set(Col::Frame, n);
            f.set(Col::FrameUs, 16_000);
            f
        })
        .collect();
    for f in &mut v[1000..1100] {
        f.set(Col::Flags, flags::OUR_MENU);
        f.set(Col::FrameUs, if f.frame() % 10 == 0 { 120_000 } else { 16_000 });
    }
    let s = summary(&v, 0);
    assert_eq!(s.frames, 1900);
    assert!((s.low1_fps - 62.5).abs() < 1e-9, "the menu's 120 ms frames are not the run's lows: {}", s.low1_fps);
    assert_eq!(s.menu_frames, 100);
    assert_eq!(s.menu_hitches, 10);
    assert!((s.menu_seconds - (90.0 * 0.016 + 10.0 * 0.12)).abs() < 1e-9);
    assert!(s.menu_text().starts_with("menu open: 100 frames, 2.6 s, 10 hitches"), "{}", s.menu_text());
    assert!((s.feel.best5_fps - 62.5).abs() < 1e-9 && (s.feel.worst5_fps - 62.5).abs() < 1e-9);
    assert_eq!(s.feel.pairs, 1898, "no pair across the menu");
    assert_eq!(s.feel.jump_p99_ms, 0.0);
}

/// Lane fx-report (design C12 B1): two runs whose scene conditions differ
/// are not judged against each other.
#[test]
fn comparison_is_refused_when_the_scenes_differ() {
    use crate::detect::scene::Scene;
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let mut a = build(&session(dir_a.path(), 0, &[]));
    let mut b = build(&session(dir_b.path(), 2, &[]));
    // (The test sessions record no draws and no scene: nothing checked, nothing refused.)
    let c = compare::Compare::new(&a, &b);
    assert!(c.matched.comparable() && c.matched.unchecked.len() == 3, "{:?}", c.matched);
    assert!(c.md().contains("**Comparable with the baseline (A): yes. Not checked: "));
    // The same scene: judged.
    let scene = Scene { seconds: 60, draws_median: 3200, draws_frames: 3600, clock_mid: 1201, clock_first: 1201, clock_last: 1201, lock: 2, aim_mb: 19_000, ..Scene::default() };
    a.scene = scene;
    b.scene = Scene { draws_median: 3300, ..scene };
    let c = compare::Compare::new(&a, &b);
    assert_eq!(c.comparable_line(), "Comparable with the baseline (A): yes. Not checked: the fast cores' clock (not measured in both)");
    assert!(c.md().contains("| worse |") && c.json().contains("\"comparable\": true"));
    // 38% more draws, the clock not locked, timing level 1: refused, with every reason.
    b.scene = Scene { draws_median: 4430, lock: 0, timing_level: 1, ..scene };
    let c = compare::Compare::new(&a, &b);
    assert!(!c.matched.comparable());
    assert_eq!(c.matched.reasons.len(), 3, "{:?}", c.matched);
    let fps = c.rows.iter().find(|r| r.name == "mean fps").unwrap();
    assert_eq!((fps.verdict(), c.judged(fps)), (-1, None));
    let m = c.md();
    assert!(m.contains("**NOT COMPARABLE with the baseline (A): the scenes differ: 3200 draws a frame in A, 4430 in B (+38%, at most ±10%); the game clock's lock differs"), "{m}");
    assert!(m.contains("the card timing level differs: 0 in A, 1 in B"));
    assert!(m.contains("- B scene: 4430 draws a frame"));
    assert!(m.contains("| — | not judged |") && !m.contains("| worse |") && !m.contains("| better |"), "{m}");
    let page = c.html();
    assert!(page.contains("NOT COMPARABLE with the baseline (A)") && page.contains(">not judged<") && !page.contains(">worse<"));
    let j = c.json();
    assert!(j.contains("\"comparable\": false") && j.contains("\"b_is\": \"not judged\"") && !j.contains("\"b_is\": \"worse\""));
    assert!(j.contains("\"not_comparable_because\": [") && j.contains("\"delta\": null"));
}

/// Design D04 (the lows toolkit): the summary's counts over 18.2 / 20.0 /
/// 50 ms, the page's "Lows by class" section, the JSON's `lows` object.
#[test]
fn lows_by_class_in_every_form() {
    let dir = tempfile::tempdir().unwrap();
    let s = session(dir.path(), 0, &[]);
    let r = build(&s);
    let sm = &r.summary;
    assert_eq!((sm.over_18_2, sm.over_20, sm.over_50), (4, 4, 4));
    assert!((sm.over_18_2_pct - 4.0 * 100.0 / 3600.0).abs() < 1e-9, "{}", sm.over_18_2_pct);
    assert_eq!(sm.over_20_pct, sm.over_18_2_pct);
    // The lows count the same frames as the summary.
    assert_eq!((r.lows.over_18_2, r.lows.over_20, r.lows.over_50), (4, 4, 4));
    assert_eq!(r.lows.counted, sm.frames);
    assert!((r.lows.low1_fps() - sm.low1_fps).abs() < 1e-9);
    assert!((r.lows.low01_fps() - sm.low01_fps).abs() < 1e-9);
    let classes: Vec<&str> = r.lows.rows.iter().map(|x| x.class.name()).collect();
    assert!(classes.contains(&"card_long") && classes.contains(&"shader_compile") && classes.contains(&"system"), "{classes:?}");
    let page = html::page(&r);
    assert!(page.contains("Lows by class (55 fps target)"));
    assert!(page.contains("0.11% of frames over 18.2 ms (4)"), "lows header");
    let m = md::summary(&r);
    assert!(m.contains("## Lows by class (55 fps target)") && m.contains("| Card-long |"), "{m}");
    let j = json::report(&r);
    for want in ["\"lows\": {", "\"over_18_2\": 4", "\"over_20\": 4", "\"over_20_pct\": ", "\"rows\": [", "\"class\": \"card_long\"", "\"over_ms_est\": ", "\"low01\": "] {
        assert!(j.contains(want), "{want}");
    }
    // The verdicts of the detectors 557-561 are in the report.
    assert!(r.verdicts.iter().any(|v| v.detector == "slow_frames"), "slow_frames verdict");
    assert!(r.verdicts.iter().any(|v| v.detector == "fallback_50"), "fallback_50 verdict");
}
