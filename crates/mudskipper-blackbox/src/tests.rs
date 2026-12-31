//! Whole-path tests: recorder → pump → files → reader (2026-12-18).

use super::*;

fn cfg(dir: &Path) -> Config {
    let mut c = Config::new("test-build");
    c.dir = dir.to_owned();
    c.ring_bytes = 4 << 20;
    c.switches = vec![("MUD_X".into(), "1".into())];
    c.pc = vec![("card".into(), "test card".into())];
    c
}

fn test_frame(n: u64) -> FrameRec {
    let mut f = FrameRec::ZERO;
    f.set(Col::Frame, n);
    f.set(Col::TimeUs, 1_000 + n * 16_667);
    f.set(Col::FrameUs, 16_000 + n % 13);
    f.set(Col::VramInUse, (10 << 30) + n * 4096);
    f.set(Col::Uploads, n % 3);
    f
}

#[test]
fn format_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let rec = Arc::new(Recorder::new(4 << 20));
    let mut pump = Pump::create(rec.clone(), cfg(dir.path())).unwrap();
    rec.set_meta("card", "test card");
    let lock_name = rec.intern("descriptor heap");
    assert_eq!(rec.intern("descriptor heap"), lock_name);
    let mut ids = Vec::new();
    for n in 0..300 {
        rec.frame(&test_frame(n));
        if n % 10 == 0 {
            ids.push(rec.event_raw(EventKind::LateFind as u16, 0, StrId::NONE, [n, 0x7ff6_0000 + n, 2, 4096], None));
        }
        if n == 150 {
            pump.tick(&mut []).unwrap();
        }
    }
    let lh = rec.event_raw(EventKind::LockHold as u16, 3, lock_name, [2500, 1, 0, 0], None);
    let m = rec.mark("magenta flash", 1);
    rec.frame(&test_frame(300));
    let mut seen = (0usize, 0usize);
    let mut hooks: Vec<TickHook> = vec![];
    let counter = Arc::new(Mutex::new(0usize));
    let c2 = counter.clone();
    hooks.push(Box::new(move |t: &Tick<'_>| *c2.lock().unwrap() += t.frames.len() + t.events.len()));
    pump.tick(&mut hooks).unwrap();
    seen.0 += *counter.lock().unwrap();
    assert!(seen.0 > 0);

    let s = Session::open(&pump.path()).unwrap();
    assert!(!s.truncated);
    assert_eq!(s.bad_chunks, 0);
    assert_eq!(s.header.build, "test-build");
    assert_eq!(s.header.switches, vec![("MUD_X".to_string(), "1".to_string())]);
    assert_eq!(s.frames().len(), 301);
    for (n, f) in s.frames().iter().enumerate().take(300) {
        let mut want = test_frame(n as u64);
        want.set(Col::Events, f.get(Col::Events));
        assert_eq!(*f, want, "frame {n}");
    }
    // The mark's flag lands on the next frame.
    assert_ne!(s.frames()[300].get(Col::Flags) & flags::MARK, 0);
    assert_eq!(s.frames().iter().map(|f| f.get(Col::Events)).sum::<u64>(), 32);
    assert_eq!(s.events().len(), 32);
    let late: Vec<_> = s.events_of(EventKind::LateFind).collect();
    assert_eq!(late.len(), 30);
    assert_eq!(late[3].id, ids[3].0);
    assert_eq!(late[3].p, [30, 0x7ff6_0000 + 30, 2, 4096]);
    assert_eq!(late[3].frame, 30);
    let e = s.event(lh.0).unwrap();
    assert_eq!(e.kind(), Some(EventKind::LockHold));
    assert_eq!(e.aux, 3);
    assert_eq!(s.string(e.text_id()), Some("descriptor heap"));
    assert_eq!(s.note(m.0), Some("magenta flash"));
    assert_eq!(s.meta_value("card"), Some("test card"));
    assert!(s.meta.iter().any(|m| m.key.starts_with("thread.")));
    assert_eq!(s.stats.frames, 301);
    assert_eq!(s.stats.events, 32);
    let r = s.time_range_us();
    assert_eq!(s.frames_between(r.clone()).len(), 301);
    assert_eq!(s.frames_between(1_000..1_000 + 16_667 * 10).len(), 10);
    assert_eq!(s.events_between(0..u64::MAX).len(), 32);
}

#[test]
fn truncated_file_reads_up_to_its_last_whole_chunk() {
    let dir = tempfile::tempdir().unwrap();
    let rec = Arc::new(Recorder::new(4 << 20));
    let mut pump = Pump::create(rec.clone(), cfg(dir.path())).unwrap();
    for second in 0..5u64 {
        for n in 0..60 {
            rec.frame(&test_frame(second * 60 + n));
        }
        rec.event_raw(EventKind::Stall as u16, 0, StrId::NONE, [second, 0, 0, 0], None);
        pump.tick(&mut []).unwrap();
    }
    let path = pump.path();
    drop(pump);
    let bytes = std::fs::read(&path).unwrap();
    let whole = Session::from_bytes(&bytes).unwrap();
    assert_eq!(whole.frames().len(), 300);
    // Every cut after the header reads without error; frames only ever grow.
    let (_, header_end) = store::Header::decode(&bytes).unwrap();
    let mut last = 0;
    let mut truncated_seen = false;
    for cut_at in (header_end..bytes.len()).step_by(7) {
        let s = Session::from_bytes(&bytes[..cut_at]).unwrap();
        assert!(s.frames().len() >= last);
        assert!(s.frames().len() <= 300);
        last = s.frames().len();
        truncated_seen |= s.truncated;
        // A cut that ends exactly at a chunk boundary is a whole file.
        assert!(s.truncated || cut_at == header_end || s.bad_chunks == 0);
    }
    assert!(truncated_seen);
    // Cut inside the last frames chunk: that second's frames are gone, the rest read.
    let last_frames = read::chunks(&bytes)
        .unwrap()
        .filter(|c| c.kind == store::ChunkKind::Frames as u16)
        .last()
        .unwrap();
    let s = Session::from_bytes(&bytes[..last_frames.offset + 20]).unwrap();
    assert!(s.truncated);
    assert_eq!(s.frames().len(), 240);
    assert!(last >= 240, "the last whole chunk is read ({last})");
    // A damaged chunk in the middle is skipped, the rest read.
    let mut bad = bytes.clone();
    let first_chunk = read::chunks(&bytes).unwrap().next().unwrap();
    bad[first_chunk.offset + 20] ^= 0xFF;
    let s = Session::from_bytes(&bad).unwrap();
    assert_eq!(s.bad_chunks, 1);
    assert!(!s.frames().is_empty());
    // Cut inside the header: an error, not a panic.
    assert!(Session::from_bytes(&bytes[..header_end - 1]).is_err());
}

#[test]
fn rotation_splits_parts_and_keeps_the_folder_under_its_cap() {
    let dir = tempfile::tempdir().unwrap();
    // An older session's file, to be deleted first.
    let old = dir.path().join("session-1.bb");
    std::fs::write(&old, vec![0u8; 64 << 10]).unwrap();
    let past = SystemTime::now() - Duration::from_secs(3600);
    std::fs::File::options().write(true).open(&old).unwrap().set_modified(past).unwrap();

    let mut c = cfg(dir.path());
    c.part_bytes = 16 << 10;
    c.disk_bytes = 120 << 10;
    let rec = Arc::new(Recorder::new(4 << 20));
    let mut pump = Pump::create(rec.clone(), c).unwrap();
    let name = rec.intern("kept in every part");
    let mut x = 0x9E37_79B9_7F4A_7C15u64;
    for n in 0..4000u64 {
        let mut f = test_frame(n);
        // Noise, so the parts fill.
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        f.set(Col::CardUs, x);
        rec.frame(&f);
        rec.event_raw(EventKind::Reupload as u16, 0, name, [x, n, 0, 0], None);
        if n % 100 == 99 {
            pump.tick(&mut []).unwrap();
        }
    }
    pump.tick(&mut []).unwrap();
    let stats = rec.stats();
    assert!(stats.parts >= 4, "{stats:?}");
    assert!(stats.files_deleted >= 1);
    assert!(!old.exists(), "the oldest file goes first");
    let total: u64 = std::fs::read_dir(dir.path()).unwrap().flatten().map(|e| e.metadata().unwrap().len()).sum();
    // The cap is checked when a part begins; the open part may pass it by a part at most.
    assert!(total <= (120 << 10) + (16 << 10) + 8192, "{total}");
    let s = Session::open(&pump.path()).unwrap();
    assert!(s.parts.len() >= 2);
    let last = s.frames().last().unwrap().frame();
    assert_eq!(last, 3999);
    // Frames of the parts still there are whole and in order.
    assert!(s.frames().windows(2).all(|w| w[1].frame() == w[0].frame() + 1));
    // Each part carries the string table again.
    let e = s.events().last().unwrap();
    assert_eq!(s.string(e.text_id()), Some("kept in every part"));
    // A later part alone reads too.
    let one = Session::open_parts(&[s.parts.last().unwrap().clone()]).unwrap();
    assert!(one.header.part > 0);
    assert_eq!(one.string(e.text_id()), Some("kept in every part"));
}

#[test]
fn rings_lose_the_oldest_and_count_them() {
    let dir = tempfile::tempdir().unwrap();
    let rec = Arc::new(Recorder::new(1 << 20));
    let mut pump = Pump::create(rec.clone(), cfg(dir.path())).unwrap();
    let (fcap, ecap) = rec.capacities();
    for n in 0..fcap + 100 {
        rec.frame(&test_frame(n));
    }
    for n in 0..ecap + 50 {
        rec.event_raw(EventKind::Hitch as u16, 0, StrId::NONE, [n, 0, 0, 0], None);
    }
    let snap = rec.snapshot();
    assert_eq!(snap.frames.len() as u64, fcap);
    assert_eq!(snap.frames[0].frame(), 100);
    assert_eq!(snap.events.len() as u64, ecap);
    assert_eq!(snap.events[0].p[0], 50);
    assert_eq!(snap.events[0].id, 51);
    pump.tick(&mut []).unwrap();
    let st = rec.stats();
    assert_eq!((st.frames, st.frames_lost), (fcap, 100));
    assert_eq!((st.events, st.events_lost), (ecap, 50));
}

#[test]
fn strings_and_notes_are_bounded() {
    let rec = Recorder::new(64 << 10); // 8 KB of strings, 8 KB of notes
    let mut overflow = 0;
    for i in 0..2000 {
        if rec.intern(&format!("string number {i:05}")) == StrId::OVERFLOW {
            overflow += 1;
        }
    }
    assert!(overflow > 0);
    assert_eq!(lock(&rec.strings).dropped, overflow);
    let long = "x".repeat(10_000);
    assert_eq!(rec.intern(&long), StrId::OVERFLOW);
    for i in 0..100 {
        rec.event_raw(EventKind::LogEvent as u16, 0, StrId::NONE, [i, 0, 0, 0], Some(&long));
    }
    let n = lock(&rec.notes);
    assert!(n.bytes <= 8 << 10 || n.q.len() == 1);
    assert!(n.q.iter().all(|q| q.2.len() <= MAX_NOTE_LEN));
    assert!(n.lost > 0);
}

/// The one test of the process-wide API (it can start only once).
#[test]
fn global_api() {
    assert_eq!(event(EventKind::Stall, [1, 0, 0, 0]), EventId(0), "a no-op before start");
    let dir = tempfile::tempdir().unwrap();
    let mut c = cfg(dir.path());
    c.tick = Duration::from_millis(20);
    let path = start(c.clone()).unwrap().unwrap();
    assert_eq!(start(c).unwrap().as_deref(), Some(path.as_path()));
    assert!(running());
    set_meta("card", "a card");
    let seen = Arc::new(AtomicU64::new(0));
    let s2 = seen.clone();
    on_tick(Box::new(move |t: &Tick<'_>| {
        s2.fetch_add(t.frames.len() as u64, Ordering::Relaxed);
    }));
    let threads: Vec<_> = (0..4)
        .map(|t| {
            std::thread::spawn(move || {
                for k in 0..500 {
                    event(EventKind::PipelineCompile, [t, k, 0, 0]);
                }
            })
        })
        .collect();
    for n in 0..120 {
        super::frame(&test_frame(n));
    }
    for t in threads {
        t.join().unwrap();
    }
    let id = mark("look here", 0);
    assert!(id.0 > 0);
    setting("MUD_TEST", "2");
    log_event(2, "mudskipper_gpu::draw", 0xABCD, "LATE FIND: slot=3");
    flush();
    let snap = recorder().unwrap().snapshot();
    assert_eq!(snap.note(id.0), Some("look here"));
    assert_eq!(snap.frames.len(), 120);
    stop();
    assert!(seen.load(Ordering::Relaxed) >= 120);
    let s = Session::open(&path).unwrap();
    assert_eq!(s.frames().len(), 120);
    assert_eq!(s.events_of(EventKind::PipelineCompile).count(), 2000);
    assert_eq!(s.note(id.0), Some("look here"));
    let set = s.events_of(EventKind::Setting).next().unwrap();
    assert_eq!(s.string(set.text_id()), Some("MUD_TEST"));
    assert_eq!(s.note(set.id), Some("2"));
    let log = s.events_of(EventKind::LogEvent).next().unwrap();
    assert_eq!(s.string(log.text_id()), Some("mudskipper_gpu::draw"));
    assert_eq!(log.p[..2], [2, 0xABCD]);
    assert_eq!(s.meta_value("setting.MUD_TEST"), Some("2"));
    assert_eq!(s.meta_value("card"), Some("a card"));
    assert!(last_error().is_none());
}

/// Rewrite step A5 (S1, the PC freeze of 2026-12-19): after each tick the
/// writer puts the file on the disk itself, and the stats say how long that
/// took; a reader opening the file while it is still being written (as after
/// a kill or a freeze) finds every second written so far. `MUD_BB_SYNC=0`
/// leaves the old flush only.
#[test]
fn each_tick_is_synced_to_the_disk() {
    let dir = tempfile::tempdir().unwrap();
    let rec = Arc::new(Recorder::new(4 << 20));
    let mut pump = Pump::create(rec.clone(), cfg(dir.path())).unwrap();
    let mut worst = 0u64;
    for second in 0..5u64 {
        for n in 0..60 {
            rec.frame(&test_frame(second * 60 + n));
        }
        pump.tick(&mut []).unwrap();
        pump.sync().unwrap();
        let s = Session::open(&pump.path()).unwrap();
        assert!(!s.truncated);
        assert_eq!(s.frames().len() as u64, (second + 1) * 60);
        worst = worst.max(rec.stats().sync_max_us);
    }
    let st = rec.stats();
    assert_eq!(st.syncs, 5);
    assert!(st.sync_max_us > 0 && st.sync_max_us == worst);
    eprintln!("black box sync: worst {} us of {} syncs", st.sync_max_us, st.syncs);
    // The next tick's stats chunk carries the counts to the file.
    rec.frame(&test_frame(300));
    pump.tick(&mut []).unwrap();
    let s = Session::open(&pump.path()).unwrap();
    assert_eq!(s.stats.syncs, 5);

    let mut off = cfg(dir.path());
    off.sync = false;
    let rec = Arc::new(Recorder::new(4 << 20));
    let mut pump = Pump::create(rec.clone(), off).unwrap();
    rec.frame(&test_frame(0));
    pump.tick(&mut []).unwrap();
    pump.sync().unwrap();
    assert_eq!(rec.stats().syncs, 0);
}

/// Plan G1 (2026-12-19): one word rule for an on/off switch's off.
#[test]
fn says_off_words() {
    for v in ["", " ", "0", " 0 ", "off", "OFF", " Off ", "false", "False", "no", "NO"] {
        assert!(says_off(v), "{v:?}");
    }
    for v in ["1", "on", "yes", "true", "2", "00", "front", "o", "nope"] {
        assert!(!says_off(v), "{v:?}");
    }
}
