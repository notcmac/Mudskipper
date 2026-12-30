//! The importer on excerpts of real runs (tests/fixtures, 2026-12-18):
//! collapse-play-log.txt + collapse-recording.txt (a VRAM collapse, mark 5
//! at frame 37646) and reupload-play-log.txt (REUPLOAD TRACE / SETTLED);
//! the logs' excerpts are named .txt for the asset policy.

use super::*;
use crate::read::Session;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join(name)
}

fn import(log: &str, rec: Option<&str>) -> Session {
    let dir = tempfile::tempdir().unwrap();
    let rec = rec.map(fixture);
    let path = from_logs(&fixture(log), rec.as_deref(), dir.path()).unwrap();
    assert!(
        path.file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("imported-")
    );
    Session::open(&path).unwrap()
}

const MIB: u64 = 1 << 20;

#[test]
fn collapse_frames_are_counted_and_numbered_by_the_log() {
    let s = import("collapse-play-log.txt", Some("collapse-recording.txt"));
    assert_eq!(s.bad_chunks, 0);
    // 113 frame lines (18626..=18738), the recording's frame 18631 just before mark 5 = frame 37646.
    assert_eq!(s.frames().len(), 113);
    assert_eq!(s.meta_value("import.frame_offset"), Some("19015"));
    assert_eq!(s.frames()[0].frame(), 18626 + 19015);
    assert_eq!(s.frames().last().unwrap().frame(), 18738 + 19015);
    let f = s.frames()[0];
    assert_eq!(f[Col::FrameUs], 19_100);
    assert_eq!(f[Col::CardUs], 19_100);
    assert_eq!(f[Col::SubmitUs], 15_300);
    assert_eq!(f[Col::Draws], 147);
    assert_eq!(f[Col::PresentCallUs], 200);
    assert_eq!(f[Col::LineWorkUs], 18_800);
    // Times rise and sit on the log's clock (the log began 04:08:05).
    assert!(
        s.frames()
            .windows(2)
            .all(|w| w[0].time_us() < w[1].time_us())
    );
    assert!(f.time_us() > 400_000_000);
    // The two hitches flagged on their frames, with events.
    let hitched: Vec<u64> = s
        .frames()
        .iter()
        .filter(|f| f[Col::Flags] & flags::HITCH != 0)
        .map(|f| f.frame())
        .collect();
    assert!(
        hitched.contains(&(18707 + 19015)) && hitched.contains(&(18718 + 19015)),
        "{hitched:?}"
    );
    let hitches: Vec<&EventRec> = s.events_of(EventKind::Hitch).collect();
    assert_eq!(hitches.len(), 2);
    assert_eq!(hitches[0].p[0], 68_300);
    assert_eq!(hitches[0].p[1], 30_700);
    assert_eq!(hitches[0].frame as u64, 18707 + 19015);
    assert!(s.note(hitches[0].id).unwrap().contains("textures uploaded"));
}

#[test]
fn collapse_budget_and_vram_values() {
    let s = import("collapse-play-log.txt", Some("collapse-recording.txt"));
    let start = s.header.started_unix_ms * 1000;
    // 2026-12-17T04:14:52.430724Z: budget 20091 MB, in use 18099 MB.
    let policy_at = (days_from_civil(2026, 12, 17) * 86_400_000_000
        + parse_tod("04:14:52.430724").unwrap()) as u64;
    let after = s
        .frames()
        .iter()
        .find(|f| f.time_us() + start >= policy_at)
        .unwrap();
    assert_eq!(after[Col::VramBudget], 20091 * MIB);
    assert_eq!(after[Col::VramInUse], 18099 * MIB);
    // The ledger at 04:14:50.46: 17284 MB counted, 961 MB of it unknown
    // (the driver's …) → 16323 MB noted by owner; 214 blocks, holes 704 MB.
    assert_eq!(after[Col::VramOurs], 16323 * MIB);
    assert_eq!(after[Col::VramBlocks], 214);
    assert_eq!(after[Col::VramHoles], 704 * MIB);
    // The first frame (04:14:50.70) has the ledger but not yet a policy line.
    let first = s.frames()[0];
    assert_eq!(first[Col::VramOurs], 16323 * MIB);
    assert_eq!(first[Col::VramBudget], 20091 * MIB, "the ledger's budget");
    // RAM at 04:14:53.54: the private working set 18235 MB (not the
    // private commit, 37621 MB, which holds the card's memory too; it goes
    // to the meta).
    assert_eq!(s.frames().last().unwrap()[Col::RamPrivate], 18235 * MIB);
    assert_eq!(s.meta_value("import.ram_commit_peak_mb"), Some("37621"));
    // The recording's windows refused for room reach the frames.
    // (99, 148, 207, 248 at 04:14:51.1, 52.1, 53.2, 54.2: the last frame, 54.18, has 207.)
    assert_eq!(first[Col::VramOnBus], 0);
    assert_eq!(s.frames().last().unwrap()[Col::VramOnBus], 207);
    // Ray-tracing builds and DirectStorage requests land on frames.
    let rt: u64 = s.frames().iter().map(|f| f[Col::RtBuilds]).sum();
    assert!(rt >= 395 + 477 + 148, "{rt}");
    let ds: u64 = s.frames().iter().map(|f| f[Col::DsServed]).sum();
    assert_eq!(ds, 37596);
}

#[test]
fn collapse_known_events() {
    let s = import("collapse-play-log.txt", Some("collapse-recording.txt"));
    let late: Vec<&EventRec> = s.events_of(EventKind::LateFind).collect();
    assert_eq!(late.len(), 7);
    assert_eq!(late[0].p[0], 110);
    assert_eq!(late[0].p[1], 0xd61cf0000);
    // As the game's own LateFind: (after the upload, stale least, most,
    // since the writer), the shape, aux = writers / look / kept.
    use crate::payload::{CHECK_UNSTEADY, NONE16, unpack_late_aux, unpack_u16x4};
    assert_eq!(unpack_u16x4(late[0].p[2]), [20667, 400, 20667, NONE16]);
    assert_eq!(crate::unpack_fmt_w_h(late[0].p[3]), (41, 128, 72));
    assert_eq!(unpack_late_aux(late[0].aux & !crate::AUX_NOTE), (0, CHECK_UNSTEADY, true));
    assert!(s.note(late[0].id).unwrap().starts_with("slot=110 "));
    let marked: Vec<&EventRec> = s.events_of(EventKind::MarkedFind).collect();
    assert_eq!(marked.len(), 40);
    // "frames_after_upload=143 found_by=guard writer=guard 1f ago".
    let m = marked.iter().find(|e| e.p[0] == 104549).unwrap();
    assert_eq!(unpack_u16x4(m.p[2])[..2], [143, 1]);
    assert_eq!(m.aux as u8, 0b100, "guard");
    assert_eq!(crate::unpack_fmt_w_h(m.p[3]).1, 512);
    // One mark (the log's, not again from the recording), on frame 37646.
    let marks: Vec<&EventRec> = s.events_of(EventKind::Mark).collect();
    assert_eq!(marks.len(), 1);
    assert_eq!((marks[0].p[0], marks[0].frame), (5, 37646));
    assert_eq!(s.note(marks[0].id), Some("F4"));
    // The frame after the mark carries the flag.
    let flagged: Vec<u64> = s
        .frames()
        .iter()
        .filter(|f| f[Col::Flags] & flags::MARK != 0)
        .map(|f| f.frame())
        .collect();
    assert_eq!(flagged, vec![18632 + 19015]);
    // Other WARN lines as log events with their target.
    let logs: Vec<&EventRec> = s.events_of(EventKind::LogEvent).collect();
    assert_eq!(logs.len(), 3);
    assert_eq!(s.string(logs[0].text_id()), Some("mudskipper_gpu::draw"));
    assert_eq!(logs[0].p[0], 2);
    // Per-frame counts follow the events within the frames' span.
    let counted: u64 = s
        .frames()
        .iter()
        .map(|f| f[Col::LateFinds] + f[Col::MarkedFinds])
        .sum();
    let last = s.frames().last().unwrap().time_us();
    let within = s
        .events()
        .iter()
        .filter(|e| {
            matches!(e.kind(), Some(EventKind::LateFind | EventKind::MarkedFind)) && e.us <= last
        })
        .count() as u64;
    assert_eq!(counted, within);
    // Header facts.
    assert!(s.header.switches.iter().any(|(k, _)| k == "MUD_RT_HOST"));
    assert!(
        s.header
            .pc
            .iter()
            .any(|(k, v)| k == "gpu" && v.contains("RX 1000 TEST"))
    );
    // Event ids are 1.. in time order.
    assert!(
        s.events()
            .iter()
            .enumerate()
            .all(|(i, e)| e.id == i as u64 + 1)
    );
}

#[test]
fn reupload_trace_and_settled_without_a_recording() {
    let s = import("reupload-play-log.txt", None);
    assert_eq!(s.meta_value("import.frames_from"), Some("log"));
    let up: Vec<&EventRec> = s.events_of(EventKind::Reupload).collect();
    assert_eq!(up.len(), 3);
    assert_eq!(up[0].p[0], 11835);
    assert_eq!(up[0].p[2], 176128);
    assert_eq!(crate::unpack_fmt_w_h(up[0].p[3]), (72, 512, 512));
    let settled: Vec<&EventRec> = s.events_of(EventKind::ReuploadSettled).collect();
    assert_eq!(settled.len(), 3);
    assert!(settled.iter().all(|e| e.p[2] == 1));
    assert_eq!(settled[0].p[3], 8);
    assert_eq!(s.events_of(EventKind::LateFind).count(), 1);
    // The budget change names its frame.
    let b: Vec<&EventRec> = s.events_of(EventKind::BudgetChange).collect();
    assert_eq!(b.len(), 1);
    assert_eq!(
        (b[0].p[0], b[0].p[1], b[0].p[2]),
        (23748 * MIB, 21780 * MIB, 16437 * MIB)
    );
    assert_eq!(b[0].frame, 34412);
    let mark = s.events_of(EventKind::Mark).next().unwrap();
    assert_eq!(mark.frame, 35010);
}

#[test]
fn lines_by_hand() {
    let mut imp = Importer::new();
    imp.log_line(&strip_ansi(
        "2026-12-18T01:00:00.000000Z \x1b[33m WARN\x1b[0m \x1b[2mmudskipper_gpu::gaps\x1b[0m: STALL: the process stood still, ending at this line's time (a time-critical thread asked to wake in 1 ms woke 250 ms later; crate::gaps) ms=250 began_at_ms=1000",
    ));
    imp.log_line("2026-12-18T01:00:01.000000Z ERROR mudskipper_gpu::host: the device was removed reason=0x887a0006");
    imp.log_line("not a log line");
    imp.recording_line(
        "Mudskipper recording · started 2026-12-18 00:59:59.000 · engine: AMD (Mudskipper)",
    );
    imp.recording_line(
        "01:00:00.500 +00:01.5  frame 7 40.0 ms | card 30.0 ms · submit 12.0 ms · draws 900, 5 skipped | game's present +40.0 ms · shown 1.0 ms after · Present 0.3 ms · game held 0.0 ms | line worked 10.0 ms · stood at nothing 2.0 ms · stood at a fence 1.5 ms | waited for the submission lock 0.5 ms · waited for the card: lists in the air 3.0 ms | preparing (ms): card steps planned 0.3 | 3 shaders made, 2 compiled (12.5 ms) · 4 textures uploaded (2.0 MB) · why skipped: 3 being made, 2 unbound · 6 slots waited for new textures: 3 kept the same texture moved, 2 stand-in, 1 stand-in for another size · storage requests: 2 failed, 1 short · slots blanked: 4 gray where a texture was (written 4), 1 gray where nothing was, 2 black (null views) · the title in our calls 5.5 ms: the present 5.0 ms (1) | game threads in the frame's 40.0 ms, ms on and off the processor: main 8.0 on, 32.0 off, wait+render 6.0 on, 34.0 off, our line 9.0 on, 31.0 off | busiest's waits (thread 1, started at title+0x1; 0 of 0 waits begun on the slow cores): none; its time off the processor 1.2 ms, not in a wait seen 0.7 | pager: 8 commits, 1 decommits, 0.66 ms in them | HITCH",
    );
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("x.bb");
    let got = imp.write(&path, "x").unwrap();
    assert_eq!((got.frames, got.events), (1, 2));
    let s = Session::open(&path).unwrap();
    let f = s.frames()[0];
    let want = [
        (Col::Frame, 7),
        (Col::FrameUs, 40_000),
        (Col::CardUs, 30_000),
        (Col::SubmitUs, 12_000),
        (Col::Draws, 900),
        (Col::PresentCallUs, 300),
        (Col::LineWorkUs, 10_000),
        (Col::WaitTitleUs, 2_000),
        (Col::WaitFenceUs, 1_500),
        (Col::WaitLockUs, 500),
        (Col::WaitQueueUs, 3_000),
        (Col::ShadersMade, 3),
        (Col::ShadersCompiled, 2),
        (Col::CompileUs, 12_500),
        (Col::Uploads, 4),
        (Col::UploadBytes, 2 * MIB),
        (Col::SkipBeingMade, 3),
        (Col::SkipUnbound, 2),
        (Col::SkipOther, 0),
        (Col::SlotsHeld, 6),
        (Col::StandIns, 3),
        (Col::StorageFaults, 3),
        (Col::SlotsGray, 5),
        (Col::SlotsBlanked, 2),
        (Col::TitleCallUs, 5_500),
        (Col::TitleMainCpuUs, 8_000),
        (Col::TitleRenderCpuUs, 6_000),
        (Col::TitleOffCpuUs, 700),
        (Col::PagerCommits, 8),
        (Col::StallUs, 250_000),
    ];
    for (c, v) in want {
        assert_eq!(f[c], v, "{}", c.name());
    }
    assert_ne!(f[Col::Flags] & flags::HITCH, 0);
    let stall = s.events_of(EventKind::Stall).next().unwrap();
    assert_eq!(stall.p[0], 250_000);
    let err = s.events_of(EventKind::LogEvent).next().unwrap();
    assert_eq!(err.p[0], 1);
    assert_eq!(
        s.note(err.id),
        Some("the device was removed reason=0x887a0006")
    );
}

#[test]
fn helpers() {
    assert_eq!(strip_ansi("a\x1b[1;31mb\x1b[0mc"), "abc");
    assert_eq!(days_from_civil(1970, 1, 1), 0);
    assert_eq!(days_from_civil(2026, 12, 18) * 86_400, 1_797_552_000);
    assert_eq!(
        recording_name_time("recording-2026-12-18-011617.txt"),
        Some((1_797_552_000 + 3600 + 16 * 60 + 17) * 1_000_000)
    );
    assert_eq!(kv("a=1 xslot=3 slot=0x10 k=\"q r\"", "slot"), Some("0x10"));
    assert_eq!(kv_num("slot=0x10", "slot"), Some(16));
    assert_eq!(kv("k=\"q r\" z=1", "k"), Some("q r"));
    assert_eq!(format_code("BC7_UNORM_SRGB"), 99);
    assert_eq!(shape_hash("slot=12 at 0xff"), shape_hash("slot=7 at 0x1a"));
    assert_ne!(shape_hash("slot=12"), shape_hash("slots=12"));
}

/// By hand: `BB_IMPORT_LOGS=<log>[;<log>…] cargo test -p mudskipper-blackbox
/// import_logs_named -- --ignored --nocapture` imports each (with its
/// recording, found by time) into the imported folder. (A test's variable,
/// not a game switch: no `MUD_` prefix.)
#[test]
#[ignore]
fn import_logs_named() {
    let Ok(list) = std::env::var("BB_IMPORT_LOGS") else {
        return;
    };
    for log in list.split(';').filter(|l| !l.is_empty()) {
        let t = std::time::Instant::now();
        let log = Path::new(log);
        let rec = find_recording(log).unwrap();
        let path = from_logs(log, rec.as_deref(), &imported_dir()).unwrap();
        let s = Session::open(&path).unwrap();
        println!(
            "{} + {:?} -> {} : {} frames, {} events, clock offset {} us, frame offset {}, {:.1} s",
            log.display(),
            rec,
            path.display(),
            s.frames().len(),
            s.events().len(),
            s.meta_value("import.clock_offset_us").unwrap_or("?"),
            s.meta_value("import.frame_offset").unwrap_or("?"),
            t.elapsed().as_secs_f64()
        );
        for k in crate::EventKind::ALL {
            let n = s.events_of(*k).count();
            if n > 0 {
                println!("  {} {n}", k.name());
            }
        }
    }
}

/// The per-5 s fps line moved from target `mudskipper_gpu::host` to
/// `mudskipper_gpu::host::present` with the Stage 1 split of host.rs
/// (2026-12-18): logs of both shapes give frames (the importer goes by the
/// message, not the target).
#[test]
fn fps_lines_of_the_old_and_the_new_target() {
    let fps = |target: &str, s: u32, fps: &str| {
        format!(
            "2026-12-18T01:00:{s:02}.000000Z  INFO {target}: {fps} fps, 25.0 ms/frame (5.0 preparing), 9000 draws/frame, dropped 0 without a host pipeline (0 being made, 0 left out so far) and 0 indirect"
        )
    };
    for target in ["mudskipper_gpu::host", "mudskipper_gpu::host::present"] {
        let mut imp = Importer::new();
        imp.log_line(&fps(target, 0, "40.0"));
        imp.log_line(&fps(target, 5, "40.0"));
        imp.log_line(&fps(target, 10, "40.0"));
        assert_eq!(imp.fps_lines.len(), 3, "{target}");
        assert_eq!((imp.fps_lines[0].1, imp.fps_lines[0].2, imp.fps_lines[0].3), (40.0, 25.0, 9000.0), "{target}");
        let dir = tempfile::tempdir().unwrap();
        let got = imp.write(&dir.path().join("x.bb"), "x").unwrap();
        assert!(got.frames > 0, "{target}: frames from the fps lines");
    }
}

#[test]
fn the_pager_line_gives_the_title_pool_and_the_arena() {
    let m = "PAGER (MUD_PAGER) a second: handed out 2.0 CPU blocks; in use 2664.6 MB of maps by its count, 4249.7 MB by the \
             title's (budget 6236.0 MB), 6690.9 MB of mip ranges; arena committed 4828.9 MB (9.7 commits)";
    assert_eq!(super::title_pool_of(m), vec![(Col::RamTitlePoolUsed, 4249.7), (Col::RamArenaCommitted, 4828.9)]);
}

#[test]
fn the_ram_line_gives_its_owners() {
    let m = "RAM by owner: the process's private commit 26400 MB and shared commit 252 MB; The card's memory the CPU maps \
             (resizable BAR) 2338 MB (windows in blocks 908). The title's memory (a walk of 92083 regions in 211 ms), committed \
             private / views of physical pages / reserved and not committed: its GPU reaches, write-combined 947 / 2 / 5005 MB; \
             its GPU reaches, other 1188 / 0 / 25880 MB; its CPU's alone 33 / 0 / 0 MB; the texture pool's CPU window (window \
             A, or the pager's arena) 3528 / 0 / 70200 MB; in all 5696 MB private. Images 631 MB. Rust's blocks under 1 MiB in \
             mimalloc (MUD_MIMALLOC) 2042 MB committed; Rust's big blocks of 1 MiB and more (DirectStorage's read buffers, \
             translations' maps) 1442 MB, 248 MB of them kept for reuse, 0 MB of them F2's pictures; our D3D12 buffers in the \
             PC's memory 1042 MB (upload 381). Unknown less the card's own memory in use (its commit lies in the private rest on \
             this driver when the regions of a block's size, out of the working set, come to the blocks): 3877 MB. Command \
             memory (the driver's): 868 allocators, at least 868 MB (2958 host lists alive). staging blocks of textures 288 MB (18 of 16 MB)";
    let got = super::ram_owners_of(m);
    for (col, mb) in [
        (Col::RamTitleTexPool, 3528.0),
        (Col::RamTitleOther, 947.0 + 1188.0 + 33.0),
        (Col::RamImages, 631.0),
        (Col::RamMimalloc, 2042.0),
        (Col::RamBigBlocks, 1442.0),
        (Col::RamBigKept, 248.0),
        (Col::RamD3d12Pc, 1042.0),
        (Col::RamCommand, 868.0),
        (Col::RamStaging, 288.0),
        (Col::RamCardMapped, 2338.0),
        (Col::RamUnknown, 3877.0),
    ] {
        assert_eq!(got.iter().find(|g| g.0 == col).map(|g| g.1), Some(mb), "{}", col.name());
    }
}
