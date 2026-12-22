//! Image anomaly tests (2026-12-18): synthetic pictures; with `--ignored`,
//! small real fixtures (thumbnails of recorded pictures, `image-*.bin`, kept
//! outside the repository: see [`fixtures_dir`]) and
//! whole folders of thumbnails named by `BB_IMG_DIRS` (both test tools'
//! variables, not engine switches).

use super::*;
use crate::detect::{Source, View};
use crate::schema::EventRec;

const W: u32 = 240;
const H: u32 = 135;

/// A textured grey picture (a road-like noise), RGBA.
fn textured(seed: u32) -> Vec<u8> {
    let mut v = Vec::with_capacity((W * H * 4) as usize);
    let mut x = seed.wrapping_mul(2_654_435_761).max(1);
    for _ in 0..W * H {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        let l = 90 + (x % 80) as u8;
        v.extend_from_slice(&[l, l, l.saturating_sub(5), 255]);
    }
    v
}

fn paint(px: &mut [u8], w: u32, rect: (u32, u32, u32, u32), rgb: [u8; 3]) {
    for y in rect.1..rect.1 + rect.3 {
        for x in rect.0..rect.0 + rect.2 {
            let i = ((y * w + x) * 4) as usize;
            px[i..i + 3].copy_from_slice(&rgb);
        }
    }
}

fn thumb(frame: u64, px: &[u8]) -> Thumb<'_> {
    Thumb { frame, us: frame * 16_667, w: W, h: H, rgba: px }
}

fn stream_all(frames: &[Vec<u8>], first: u64, w: u32, h: u32) -> Vec<Anomaly> {
    let mut s = Stream::new();
    let mut out = Vec::new();
    for (i, f) in frames.iter().enumerate() {
        let n = first + i as u64;
        out.extend(s.push(&Thumb { frame: n, us: n * 16_667, w, h, rgba: f }));
    }
    out
}

#[test]
fn a_magenta_block_is_found_at_once() {
    let mut px = textured(1);
    paint(&mut px, W, (40, 40, 6, 20), [230, 20, 220]);
    let found = analyse(None, &thumb(7, &px));
    assert_eq!(found.len(), 1, "{found:?}");
    let a = found[0];
    assert_eq!((a.kind, a.frame), (Kind::Magenta, 7));
    assert!(a.cell.x <= 40 && a.cell.x + a.cell.w >= 46);
    assert!(a.colour[0] > 200 && a.colour[1] < 40);
}

#[test]
fn a_purple_or_pink_is_not_magenta() {
    let mut px = textured(2);
    paint(&mut px, W, (40, 40, 30, 30), [70, 30, 95]);
    paint(&mut px, W, (120, 40, 30, 30), [230, 140, 200]);
    assert!(analyse(None, &thumb(1, &px)).is_empty());
}

#[test]
fn a_one_frame_black_block_is_a_black_blip() {
    let frames: Vec<Vec<u8>> = (0..5)
        .map(|i| {
            let mut px = textured(10 + i);
            if i == 2 {
                paint(&mut px, W, (60, 45, 30, 30), [2, 2, 3]);
            }
            px
        })
        .collect();
    let found = stream_all(&frames, 100, W, H);
    assert!(found.iter().any(|a| a.kind == Kind::Black && a.frame == 102 && a.lasts == 1), "{found:?}");
    assert!(found.iter().all(|a| a.frame == 102), "{found:?}");
}

#[test]
fn a_blue_blotch_for_two_frames_then_green_for_two_is_found() {
    let frames: Vec<Vec<u8>> = (0..8)
        .map(|i| {
            let mut px = textured(20 + i);
            if i == 2 || i == 3 {
                paint(&mut px, W, (90, 60, 45, 30), [10, 10, 12]);
                paint(&mut px, W, (95, 62, 30, 20), [30, 40, 160]);
            }
            if i == 4 || i == 5 {
                paint(&mut px, W, (90, 60, 45, 30), [120, 190, 40]);
            }
            px
        })
        .collect();
    let found = stream_all(&frames, 0, W, H);
    assert!(found.iter().any(|a| a.kind == Kind::Blue && a.frame == 2 && a.lasts == 2), "{found:?}");
    assert!(found.iter().any(|a| a.kind == Kind::Green && a.frame == 4 && a.lasts == 2), "{found:?}");
}

#[test]
fn a_blue_car_driving_across_is_not_flagged() {
    let frames: Vec<Vec<u8>> = (0..12)
        .map(|i| {
            let mut px = textured(40 + i);
            paint(&mut px, W, (10 + i * 12, 70, 28, 16), [25, 40, 170]);
            px
        })
        .collect();
    let found = stream_all(&frames, 0, W, H);
    assert!(found.iter().all(|a| a.kind != Kind::Blue), "{found:?}");
}

#[test]
fn a_blue_sky_appearing_is_not_flagged() {
    let frames: Vec<Vec<u8>> = (0..6)
        .map(|i| {
            let mut px = textured(60 + i);
            if i == 2 {
                paint(&mut px, W, (0, 0, W, 30), [90, 140, 230]);
            }
            px
        })
        .collect();
    assert!(stream_all(&frames, 0, W, H).iter().all(|a| a.kind != Kind::Blue));
}

#[test]
fn a_whole_picture_flash_is_one_frame_blip() {
    let frames: Vec<Vec<u8>> = (0..5)
        .map(|i| {
            let mut px = textured(80);
            if i == 2 {
                for p in px.chunks_exact_mut(4) {
                    p[0] = p[0].saturating_add(120);
                    p[1] = p[1].saturating_add(120);
                    p[2] = p[2].saturating_add(120);
                }
            }
            px
        })
        .collect();
    let found = stream_all(&frames, 0, W, H);
    assert_eq!(found.iter().filter(|a| a.kind == Kind::FrameBlip).count(), 1, "{found:?}");
    assert!(found.iter().all(|a| a.kind != Kind::Blip), "{found:?}");
}

#[test]
fn short_or_odd_pictures_do_not_panic() {
    let px = vec![0u8; 10];
    assert!(analyse(None, &Thumb { frame: 1, us: 0, w: 480, h: 270, rgba: &px }).is_empty());
    assert!(analyse(None, &Thumb { frame: 1, us: 0, w: 3, h: 2, rgba: &px[..0] }).is_empty());
    let mut s = Stream::new();
    for f in 0..4 {
        s.push(&Thumb { frame: f, us: 0, w: 0, h: 0, rgba: &[] });
    }
}

#[test]
fn payload_round_trips() {
    let a = Anomaly {
        frame: 15_536,
        us: 295_000_123,
        kind: Kind::Green,
        lasts: 3,
        cell: Rect { x: 90, y: 60, w: 60, h: 30 },
        cells: 4,
        colour: [120, 190, 40],
        score: 0.734,
    };
    let e = EventRec { id: 9, us: 1, frame: 15_540, kind: EventKind::ImageAnomaly as u16, p: a.payload(), ..EventRec::default() };
    let b = Anomaly::from_event(&e).expect("decodes");
    assert_eq!((b.frame, b.us, b.kind, b.lasts, b.cell, b.cells, b.colour), (a.frame, a.us, a.kind, a.lasts, a.cell, a.cells, a.colour));
    assert!((b.score - 0.734).abs() < 0.001);
    let other = EventRec { kind: EventKind::Mark as u16, ..e };
    assert!(Anomaly::from_event(&other).is_none());
}

fn ev(id: u64, frame: u32, kind: EventKind, p: [u64; 4]) -> EventRec {
    EventRec { id, us: frame as u64 * 16_667, frame, kind: kind as u16, p, ..EventRec::default() }
}

#[test]
fn the_verdict_names_the_texture_changed_near_the_flash() {
    let a = Anomaly {
        frame: 500,
        us: 500 * 16_667,
        kind: Kind::Blue,
        lasts: 2,
        cell: Rect { x: 90, y: 60, w: 45, h: 30 },
        cells: 2,
        colour: [30, 40, 160],
        score: 0.8,
    };
    let fmt = crate::schema::pack_fmt_w_h(71, 1024, 1024);
    let events = vec![
        // Far away: not cited.
        ev(1, 300, EventKind::LateFind, [7, 0xAAAA, 0, fmt]),
        ev(2, 499, EventKind::LateFind, [12, 0xBEEF0000, 0, fmt]),
        ev(3, 503, EventKind::StandInBegin, [44, 0, 1, 1]),
        ev(4, 505, EventKind::ImageAnomaly, a.payload()),
    ];
    let view = View { frames: &[], events: &events, history: &[], source: Source::None, online: false };
    let v = anomalies(&view);
    assert_eq!(v.len(), 1, "{v:?}");
    let v = &v[0];
    assert_eq!(v.frames, (500, 501));
    assert!(v.cause.contains("slot 12") && v.cause.contains("0xbeef0000") && v.cause.contains("1024x1024"), "{}", v.cause);
    assert!(v.events.contains(&2) && v.events.contains(&3) && !v.events.contains(&1));
    assert!(v.confidence > 0.6);
    assert_eq!(v.severity, Severity::Problem);
}

/// Lane tex-late: a marked find of a BC1 texture past the fill hold's window
/// with a DirectStorage read landed a frame before is named as a mid-fill
/// re-upload, over a plain marked find nearer the picture.
#[test]
fn a_midfill_reupload_is_named_as_the_mechanism() {
    let a = Anomaly {
        frame: 800,
        us: 800 * 16_667,
        kind: Kind::Black,
        lasts: 1,
        cell: Rect {
            x: 120,
            y: 240,
            w: 60,
            h: 30,
        },
        cells: 2,
        colour: [6, 7, 7],
        score: 0.8,
    };
    let fmt = crate::schema::pack_fmt_w_h(71, 512, 512);
    let pk = crate::payload::pack_u16x4;
    let mut mid = ev(
        1,
        798,
        EventKind::MarkedFind,
        [35842, 0x2287648000, pk(5, 1, 0, 0), fmt],
    );
    mid.aux = crate::payload::marked_aux(1 | 1 << 5, 3);
    let mut plain = ev(
        2,
        800,
        EventKind::MarkedFind,
        [
            130,
            0xd61e00000,
            pk(4, 0xFFFF, 0, 0),
            crate::schema::pack_fmt_w_h(41, 128, 72),
        ],
    );
    plain.aux = crate::payload::marked_aux(0, 3);
    let events = vec![mid, plain, ev(3, 800, EventKind::ImageAnomaly, a.payload())];
    let view = View {
        frames: &[],
        events: &events,
        history: &[],
        source: Source::None,
        online: false,
    };
    let v = anomalies(&view);
    assert!(
        v[0].cause.contains("slot 35842") && v[0].cause.contains("mid-fill re-upload"),
        "{}",
        v[0].cause
    );
    assert!(
        v[0].next
            .iter()
            .any(|n| n.contains("MUD_FILL_HOLD_STREAMING"))
    );
}

#[test]
fn without_texture_events_the_verdict_says_what_is_missing() {
    let a = Anomaly { frame: 10, us: 0, kind: Kind::Magenta, lasts: 1, cell: Rect::default(), cells: 1, colour: [220, 30, 200], score: 0.9 };
    let b = Anomaly { frame: 14, ..a };
    let c = Anomaly { frame: 400, ..a };
    let events = vec![ev(1, 10, EventKind::ImageAnomaly, a.payload()), ev(2, 14, EventKind::ImageAnomaly, b.payload()), ev(3, 400, EventKind::ImageAnomaly, c.payload())];
    let view = View { frames: &[], events: &events, history: &[], source: Source::None, online: false };
    let v = anomalies(&view);
    assert_eq!(v.len(), 2, "two episodes: {v:?}");
    assert_eq!(v[0].frames, (10, 14));
    assert!(v[0].missing.iter().any(|m| m.contains("MUD_REUPLOAD_TRACE")));
    assert!((v[0].confidence - 0.3).abs() < 1e-6);
}

#[test]
fn the_detector_is_registered() {
    assert!(crate::detect::DETECTORS.iter().any(|d| d.id == 50 && d.name == "image_anomaly"));
}

/// Magenta and a whole-picture flash recorded while running (2026-12-18,
/// the engine's image check): the online detectors give a Problem verdict
/// for each, the first opens an automatic case, the second (within 2
/// minutes) is held back by the throttle, and one after that opens another.
#[test]
fn magenta_and_frame_blips_open_automatic_cases_throttled() {
    use crate::case::{CaseConfig, Cases};
    use crate::detect::Online;
    let anomaly = |frame: u64, kind: Kind| Anomaly { frame, us: frame * 16_667, kind, lasts: 1, cell: Rect::default(), cells: 1, colour: [220, 30, 200], score: 0.9 };
    let mut online = Online::new();
    let mut cases = Cases::new(CaseConfig::default());
    let mut opened = Vec::new();
    for (id, (frame, kind)) in [(100, Kind::Magenta), (1_000, Kind::FrameBlip), (10_000, Kind::Magenta)].into_iter().enumerate() {
        let a = anomaly(frame, kind);
        let e = ev(id as u64 + 1, frame as u32, EventKind::ImageAnomaly, a.payload());
        let e = EventRec { us: a.us, ..e };
        let verdicts = online.feed(a.us, &[], &[e]);
        assert!(verdicts.iter().any(|v| v.severity >= Severity::Problem), "{kind:?}: {verdicts:?}");
        for v in verdicts {
            let rec = EventRec { id: 100 + id as u64, us: a.us, frame: frame as u32, kind: EventKind::Verdict as u16, p: v.payload(), ..EventRec::default() };
            opened.push(cases.verdict(&rec).is_some());
        }
    }
    // Frame 1000 is 15 s after frame 100 (throttled); frame 10000 is 165 s after.
    assert_eq!(opened, [true, false, true]);
    assert_eq!(cases.throttled, 1);
}

// ---- real thumbnails ----

/// A fixture: "MUDTHMB1", u32 w, u32 h, u32 n, n × (u64 frame, u64 us),
/// u32 raw length, zlib(RGB rows of every picture).
struct Fixture {
    w: u32,
    h: u32,
    frames: Vec<(u64, u64)>,
    rgba: Vec<Vec<u8>>,
}

/// Where the real thumbnails are: `BB_IMG_FIXTURES` (a test tool's
/// variable, not an engine switch), else
/// `%LOCALAPPDATA%\mudskipper\blackbox\test-fixtures`. They are made from the
/// game's own pictures, so they are kept outside the repository
/// (2026-12-18); the tests using them are `--ignored` and skip when the
/// folder or file is not there.
fn fixtures_dir() -> Option<std::path::PathBuf> {
    if let Some(d) = std::env::var_os("BB_IMG_FIXTURES").filter(|d| !d.is_empty()) {
        return Some(d.into());
    }
    let local = std::env::var_os("LOCALAPPDATA")?;
    Some(std::path::Path::new(&local).join("mudskipper").join("blackbox").join("test-fixtures"))
}

/// The fixture `name`, or `None` (said on stderr) when it is not on disk.
fn fixture(name: &str) -> Option<Fixture> {
    let Some(path) = fixtures_dir().map(|d| d.join(name)).filter(|p| p.is_file()) else {
        eprintln!("skipped: {name} not found (set BB_IMG_FIXTURES or put it in %LOCALAPPDATA%\\mudskipper\\blackbox\\test-fixtures)");
        return None;
    };
    let b = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    assert_eq!(&b[..8], b"MUDTHMB1");
    let u32_at = |o: usize| u32::from_le_bytes(b[o..o + 4].try_into().expect("4 bytes"));
    let u64_at = |o: usize| u64::from_le_bytes(b[o..o + 8].try_into().expect("8 bytes"));
    let (w, h, n) = (u32_at(8), u32_at(12), u32_at(16) as usize);
    let frames: Vec<(u64, u64)> = (0..n).map(|i| (u64_at(20 + i * 16), u64_at(28 + i * 16))).collect();
    let at = 20 + n * 16;
    let raw_len = u32_at(at) as usize;
    let raw = crate::store::decompress(&b[at + 4..], raw_len).expect("inflates");
    let one = (w * h * 3) as usize;
    let rgba = raw
        .chunks_exact(one)
        .map(|rgb| rgb.chunks_exact(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect())
        .collect();
    Some(Fixture { w, h, frames, rgba })
}

impl Fixture {
    fn thumb(&self, i: usize) -> Thumb<'_> {
        Thumb { frame: self.frames[i].0, us: self.frames[i].1, w: self.w, h: self.h, rgba: &self.rgba[i] }
    }

    fn stream(&self) -> Vec<Anomaly> {
        let mut s = Stream::new();
        (0..self.frames.len()).flat_map(|i| s.push(&self.thumb(i))).collect()
    }
}

#[test]
#[ignore = "needs the real thumbnails outside the repository (BB_IMG_FIXTURES)"]
fn real_magenta_sign_post_is_found() {
    let Some(f) = fixture("image-magenta.bin") else { return };
    // The post is magenta on every picture.
    for i in 0..f.frames.len() {
        let found = analyse(None, &f.thumb(i));
        assert!(found.iter().any(|a| a.kind == Kind::Magenta), "picture {i}: {found:?}");
    }
}

#[test]
#[ignore = "needs the real thumbnails outside the repository (BB_IMG_FIXTURES)"]
fn real_whole_picture_flash_is_found() {
    let Some(f) = fixture("image-flash.bin") else { return };
    let found = f.stream();
    let flash = f.frames[1].0;
    assert!(found.iter().any(|a| a.kind == Kind::FrameBlip && a.frame == flash && a.lasts == 1), "{found:?}");
}

/// Real road pictures with the reported road flicker painted in: a patch
/// red-brown, then black with blue blotches, then olive/lime, then normal.
#[test]
#[ignore = "needs the real thumbnails outside the repository (BB_IMG_FIXTURES)"]
fn road_flicker_on_real_pictures_is_found() {
    let Some(mut f) = fixture("image-road.bin") else { return };
    let (w, h) = (f.w, f.h);
    // Where the user saw it: x 900-1700, y 600-700 of 1920x1080.
    let patch = (w * 225 / 480, h * 150 / 270, w * 200 / 480, h * 25 / 270);
    let blot = (patch.0 + patch.2 / 4, patch.1 + 2, patch.2 / 2, patch.3 * 2 / 3);
    for (i, px) in f.rgba.iter_mut().enumerate() {
        match i {
            2 | 3 => paint(px, w, patch, [120, 60, 40]),
            4 | 5 => {
                paint(px, w, patch, [8, 8, 12]);
                paint(px, w, blot, [40, 30, 150]);
            }
            6 | 7 => paint(px, w, patch, [130, 185, 45]),
            _ => {}
        }
    }
    let found = f.stream();
    let first = f.frames[0].0;
    assert!(found.iter().any(|a| a.kind == Kind::Blue && a.frame == first + 4), "{found:?}");
    assert!(found.iter().any(|a| a.kind == Kind::Green && a.frame == first + 6), "{found:?}");
    assert!(found.iter().any(|a| a.kind == Kind::Blip && a.frame == first + 2), "{found:?}");
    // Nothing on the untouched pictures.
    assert!(found.iter().all(|a| (first + 2..=first + 7).contains(&a.frame)), "{found:?}");
}

/// Normal pictures: a green bridge, blue and purple trucks, a pole passing
/// close, a road. No colour or flat anomaly; at most one blip, except the
/// pole, which crosses a third of the picture a frame (a blip of motion no
/// cell grid can tell from a flash).
#[test]
#[ignore = "needs the real thumbnails outside the repository (BB_IMG_FIXTURES)"]
fn real_normal_pictures_give_no_colour_anomalies() {
    for name in ["image-normal-bridge.bin", "image-normal-trucks.bin", "image-normal-pole.bin", "image-road.bin"] {
        let Some(f) = fixture(name) else { continue };
        let found = f.stream();
        let bad: Vec<_> = found.iter().filter(|a| a.kind != Kind::Blip).collect();
        assert!(bad.is_empty(), "{name}: {bad:?}");
        if name != "image-normal-pole.bin" {
            assert!(found.len() <= 1, "{name}: {found:?}");
        }
    }
}

/// `BB_IMG_DIRS=<dir>;<dir>` of `<frame 8 digits>_<us>.rgba` files
/// (480x270 RGBA): prints what each folder gives.
#[test]
#[ignore = "needs thumbnails on disk"]
fn real_folders() {
    let Ok(dirs) = std::env::var("BB_IMG_DIRS") else { return };
    for dir in dirs.split(';').filter(|d| !d.is_empty()) {
        let mut names: Vec<_> = std::fs::read_dir(dir).expect("a folder").filter_map(|e| e.ok()).map(|e| e.path()).collect();
        names.sort();
        let mut s = Stream::new();
        let mut found = Vec::new();
        let started = std::time::Instant::now();
        for p in &names {
            let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or_default().to_string();
            let (frame, us) = stem.split_once('_').map(|(a, b)| (a.parse().unwrap_or(0), b.parse().unwrap_or(0))).unwrap_or((0, 0));
            let px = std::fs::read(p).expect("a file");
            found.extend(s.push(&Thumb { frame, us, w: 480, h: 270, rgba: &px }));
        }
        let took = started.elapsed();
        let mut frames_hit = std::collections::BTreeSet::new();
        for a in &found {
            for f in a.frame..a.frame + a.lasts.max(1) as u64 {
                frames_hit.insert(f);
            }
        }
        println!("== {dir}: {} pictures, {} anomalies on {} pictures, {:.2} ms a picture", names.len(), found.len(), frames_hit.len(), took.as_secs_f64() * 1e3 / names.len().max(1) as f64);
        for k in Kind::ALL {
            let n = found.iter().filter(|a| a.kind == k).count();
            if n > 0 {
                println!("  {}: {n}", k.name());
            }
        }
        for a in &found {
            println!("  f{} {}", a.frame, a.describe());
        }
    }
}

// ---- false positives of session-1797564062 (2026-12-18) ----

#[test]
fn static_magenta_ui_is_not_flagged_a_flash_is() {
    let ui: Vec<Vec<u8>> = (0..8)
        .map(|i| {
            let mut px = textured(40 + i);
            paint(&mut px, W, (100, 0, 20, 10), [176, 76, 181]);
            px
        })
        .collect();
    assert!(stream_all(&ui, 100, W, H).iter().all(|a| a.kind != Kind::Magenta), "the map's UI");
    let flash: Vec<Vec<u8>> = (0..5)
        .map(|i| {
            let mut px = textured(60 + i);
            if i == 2 {
                paint(&mut px, W, (40, 40, 6, 20), [230, 20, 220]);
            }
            px
        })
        .collect();
    let found = stream_all(&flash, 200, W, H);
    assert!(found.iter().any(|a| a.kind == Kind::Magenta && a.frame == 202), "{found:?}");
}

/// A picture darkened toward red at its edges and tinted red all over for a
/// frame (the title's damage effect).
fn damaged(seed: u32) -> Vec<u8> {
    let mut px = textured(seed);
    for p in px.chunks_exact_mut(4) {
        p[0] = p[0].saturating_add(40);
        p[1] /= 2;
        p[2] /= 2;
    }
    paint(&mut px, W, (0, 120, W, 15), [40, 5, 5]);
    px
}

#[test]
fn a_red_damage_tint_is_not_an_anomaly() {
    let frames: Vec<Vec<u8>> = (0..6).map(|i| if i == 2 || i == 3 { damaged(70 + i) } else { textured(70 + i) }).collect();
    let found = stream_all(&frames, 300, W, H);
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn a_dark_red_edge_is_not_a_black_block() {
    let frames: Vec<Vec<u8>> = (0..5)
        .map(|i| {
            let mut px = textured(80 + i);
            if i == 2 {
                paint(&mut px, W, (60, 120, 45, 15), [40, 5, 5]);
            }
            px
        })
        .collect();
    assert!(stream_all(&frames, 400, W, H).iter().all(|a| a.kind != Kind::Black));
}

fn frame_rec(n: u64, loading: bool) -> crate::FrameRec {
    let mut f = crate::FrameRec::ZERO;
    f.set(crate::Col::Frame, n);
    f.set(crate::Col::TimeUs, n * 16_667);
    f.set(crate::Col::Flags, if loading { crate::flags::LOADING } else { 0 });
    f
}

#[test]
fn anomalies_on_loading_screens_and_just_after_are_left_out() {
    let a = Anomaly { frame: 10, us: 0, kind: Kind::Black, lasts: 1, cell: Rect::default(), cells: 1, colour: [5, 5, 5], score: 0.9 };
    let frames: Vec<crate::FrameRec> = (0..200).map(|n| frame_rec(n, n < 50)).collect();
    let events: Vec<EventRec> =
        [10u64, 70, 150].iter().enumerate().map(|(i, &f)| ev(i as u64 + 1, f as u32, EventKind::ImageAnomaly, Anomaly { frame: f, us: f * 16_667, ..a }.payload())).collect();
    let view = View { frames: &frames, events: &events, history: &[], source: Source::None, online: false };
    let v = anomalies(&view);
    assert_eq!(v.len(), 1, "{v:?}");
    assert_eq!(v[0].frames.0, 150);
}

#[test]
fn a_slot_busy_near_every_frame_is_not_the_cause() {
    let a = Anomaly { frame: 900, us: 900 * 16_667, kind: Kind::Black, lasts: 1, cell: Rect::default(), cells: 1, colour: [5, 5, 5], score: 0.9 };
    let frames: Vec<crate::FrameRec> = (0..1200).map(|n| frame_rec(n, false)).collect();
    let mut events: Vec<EventRec> = (0..1200u32).step_by(2).map(|f| ev(10_000 + u64::from(f), f, EventKind::LateFind, [117, 0xd61d50000, 0, 0])).collect();
    events.push(ev(1, 899, EventKind::LateFind, [12, 0xBEEF0000, 0, 0]));
    events.push(ev(2, 905, EventKind::ImageAnomaly, a.payload()));
    events.sort_by_key(|e| (e.us, e.id));
    let view = View { frames: &frames, events: &events, history: &[], source: Source::None, online: false };
    let v = anomalies(&view);
    assert_eq!(v.len(), 1);
    assert!(v[0].cause.contains("slot 12") && !v[0].steps.iter().any(|s| s.text.contains("slot 117")), "{} {:?}", v[0].cause, v[0].steps);
}
