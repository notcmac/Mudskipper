//! The small performance panel, painted: the frame thread only records frame times (in the one
//! record of every view since 2026-12-22, `super::stats`, whose figures come here: [`show`]); a
//! thread of its own paints the panel twice a second (GDI, Windows' own fonts) into a picture the
//! overlay blends over the output. The drawing is the author's own, ported from his panels for
//! VIctory and Darner (`painted/*`).

// (Seen by the overlay since 2026-12-08: Mudskipper's panels, `super::mud`, paint with it.)
pub(super) mod canvas;
mod paint;
mod small;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use paint::Snapshot;

/// How often the panel is painted anew.
pub(super) const EVERY: Duration = Duration::from_millis(500);
// (What the 1 % low is of, and the 2 s after the panel opened whose frames were not counted,
// went on 2026-12-22 with the panel's own record: every view reads the one of `super::stats`,
// which counts every frame and starts anew after a pause.)
/// The shortest while a rate is figured over (ms of frames).
pub(super) const MIN_RATE_MS: f32 = 100.0;

/// The output's size the panel was last asked for, as `width << 32 | height` (0: not yet).
static OUTPUT: AtomicU64 = AtomicU64::new(0);

/// The small panel's painting thread, while the panel shows. (It was the panel's record of
/// frames too, a minute of its own that began again whenever the small panel was shown, until
/// 2026-12-22.)
struct Recorder {
    to_paint: Sender<Snapshot>,
}

static RECORDER: Mutex<Option<Recorder>> = Mutex::new(None);

/// The small panel shows these figures from now on: the title's rate over the last second
/// (`fps`), the last minute's lows and longest frame (`lows`, [`super::perf::frame_lows`]) and,
/// while frames are generated, the rate they are shown at (`shown`). Called by `super::perf`'s
/// sampler, under its lock, every [`EVERY`] while the small panel shows.
pub(super) fn show(fps: f64, lows: Option<[f32; 3]>, shown: Option<f64>) {
    let mut held = RECORDER.lock().unwrap_or_else(|e| e.into_inner());
    // The size is read again under the lock that hiding the panel takes: a present that read it
    // before F9 turned the panel off must not make a record (and a thread) anew.
    if super::perf::size() != super::perf::Size::Small {
        return;
    }
    let r = held.get_or_insert_with(|| Recorder { to_paint: painter() });
    let _ = r.to_paint.send(snapshot(fps, lows, shown));
}

/// F9 or the menu changed the panel's size to `size`: the record goes with the panel.
pub(super) fn sized(size: super::perf::Size) {
    // Under the record's lock, with the painting thread's showing the picture: what it paints for
    // the size left is not shown after this.
    let mut held = RECORDER.lock().unwrap_or_else(|e| e.into_inner());
    if size != super::perf::Size::Small {
        *held = None;
    }
    // A medium panel still being painted for the corner is not shown after the change
    // (2026-12-08: Mudskipper's panels are painted on a thread of their own, `super::mud`).
    super::mud::forget(super::Place::Corner);
    if size == super::perf::Size::Off {
        super::hide_corner();
    }
}

/// What the painter draws from [`show`]'s figures. (The rates were over the last paint's while,
/// from the panel's own counts, and the rate shown through Streamline the title's times the
/// last frame's count, until 2026-12-22: `super::perf::shown_fg_fps` measures it now.)
fn snapshot(fps: f64, lows: Option<[f32; 3]>, shown: Option<f64>) -> Snapshot {
    let (times, _, amd, _) = super::perf::generation();
    let (_, height) = output();
    Snapshot {
        fps,
        frame_ms: if fps > 0.0 { 1000.0 / fps } else { 0.0 },
        low1_fps: lows.map_or(0.0, |[ms, _, _]| 1000.0 / f64::from(ms)),
        // (No rate shown, frame generation set or not: the panel leaves its "shown" out.)
        generation: (if shown.is_some() { times } else { 0 }, amd),
        screen_fps: shown.unwrap_or(fps),
        counted: lows.is_some(),

        height,
    }
}

fn output() -> (u32, u32) {
    match OUTPUT.load(Ordering::Relaxed) {
        0 => (1920, 1080),
        v => ((v >> 32) as u32, v as u32),
    }
}

/// A painted picture: its size and straight-alpha pixels.
type Strip = Arc<(u32, u32, Vec<[u8; 4]>)>;

/// Starts the painting thread; it ends when the recorder (the sender) goes.
fn painter() -> Sender<Snapshot> {
    let (to, from) = std::sync::mpsc::channel::<Snapshot>();
    let _ = std::thread::Builder::new()
        .name("cmac-perf-panel".into())
        .spawn(move || paint_loop(from));
    to
}

fn paint_loop(from: Receiver<Snapshot>) {
    while let Ok(mut s) = from.recv() {
        // Only the newest.
        while let Ok(newer) = from.try_recv() {
            s = newer;
        }
        if RECORDER.lock().unwrap_or_else(|e| e.into_inner()).is_none() {
            continue;
        }
        let mut canvas = small::paint(&s, s.height);
        // On Mudskipper's card, as the medium panel and the specs (2026-12-08, the user: the F3
        // menu "too similar to cmac make more mudskipper"; was a flat shade).
        super::mud::card_under(&mut canvas.px, canvas.w, canvas.h, canvas.k);
        let strip = Arc::new((canvas.w, canvas.h, straight(&canvas.px)));
        // Under the record's lock, which a change of size takes: a picture made as the panel is
        // hidden is not shown after.
        let held = RECORDER.lock().unwrap_or_else(|e| e.into_inner());
        if held.is_some() && super::perf::size() == super::perf::Size::Small {
            super::show_painted_in_corner(shows(strip));
        }
    }
}

/// Premultiplied RGBA bytes as straight-alpha pixels. (`pub(super)` since 2026-12-08, for
/// Mudskipper's panels, `super::mud`.)
pub(super) fn straight(px: &[u8]) -> Vec<[u8; 4]> {
    px.chunks_exact(4)
        .map(|p| {
            let a = p[3];
            if a == 0 {
                [0, 0, 0, 0]
            } else {
                let un =
                    |c: u8| ((u32::from(c) * 255 + u32::from(a) / 2) / u32::from(a)).min(255) as u8;
                [un(p[0]), un(p[1]), un(p[2]), a]
            }
        })
        .collect()
}

/// A painter for the overlay giving `strip`, if it was painted for that output.
fn shows(strip: Strip) -> super::Painter {
    let painted_for = output();
    Arc::new(move |w, h| {
        OUTPUT.store((u64::from(w) << 32) | u64::from(h), Ordering::Relaxed);
        // (Whether it fits is the overlay's to say, once squeezed as the picture is.)
        ((w, h) == painted_for && strip.1 > 0).then(|| (strip.0, strip.1, strip.2.clone()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The figures of a last minute of `frames` frames, the first `first` ms and the rest 10 ms.
    fn figures_of(frames: usize, first: f32) -> Snapshot {
        let times = (0..frames).map(|i| if i == 0 { first } else { 10.0 });
        snapshot(100.0, super::super::perf::frame_lows(times), None)
    }

    /// The 1 % low is shown from 100 frames and includes the whole slow tail.
    #[test]
    fn low_needs_enough_frames() {
        assert!(!figures_of(0, 10.0).counted);
        assert!(!figures_of(1, 10.0).counted);
        assert!(!figures_of(99, 10.0).counted);
        assert!(figures_of(100, 10.0).counted);
        assert_eq!(figures_of(200, 90.0).low1_fps, 20.0);
    }

    /// The rate shown is the one handed over (measured, `super::perf::shown_fg_fps`), and with
    /// none the panel has no "shown" segment (2026-12-22).
    #[test]
    fn the_shown_rate_is_the_measured_one_or_left_out() {
        let with = snapshot(42.0, None, Some(79.5));
        assert_eq!((with.fps, with.screen_fps), (42.0, 79.5));
        assert!((with.frame_ms - 1000.0 / 42.0).abs() < 1e-9);
        let without = snapshot(42.0, None, None);
        assert_eq!((without.generation.0, without.screen_fps), (0, 42.0));
    }

    /// The panel over a grey picture, at several screens' sizes, written where
    /// `CMAC_PANEL_PICTURES` says (nothing is written without it).
    #[test]
    fn pictures() {
        let Some(dir) = std::env::var_os("CMAC_PANEL_PICTURES") else {
            return;
        };
        for (w, h) in [
            (1280u32, 720u32),
            (1920, 1080),
            (2560, 1440),
            (3840, 2160),
            (2560, 1600),
        ] {
            let s = Snapshot {
                fps: 60.0,
                frame_ms: 16.7,
                low1_fps: 56.0,
                generation: (2, false),
                screen_fps: 120.0,
                counted: true,
                height: h,
            };
            let mut canvas = small::paint(&s, h);
            // (On Mudskipper's card, as in the game since 2026-12-08.)
            super::super::mud::card_under(&mut canvas.px, canvas.w, canvas.h, canvas.k);
            let shown = straight(&canvas.px);
            let mut px = vec![[70u8, 80, 90]; (w * h) as usize];
            let (x0, y0) =
                super::super::panels::place((canvas.w, canvas.h), (w, h), (14 * h).div_ceil(941));
            for y in 0..canvas.h.min(h.saturating_sub(y0)) {
                for x in 0..canvas.w.min(w.saturating_sub(x0)) {
                    let [r, g, b, a] = shown[(y * canvas.w + x) as usize];
                    let d = &mut px[((y0 + y) * w + x0 + x) as usize];
                    let mix = |o: u8, c: u8| {
                        ((u32::from(c) * u32::from(a) + u32::from(o) * (255 - u32::from(a))) / 255)
                            as u8
                    };
                    *d = [mix(d[0], r), mix(d[1], g), mix(d[2], b)];
                }
            }
            let mut out = format!("P6 {w} {h} 255\n").into_bytes();
            out.extend(px.iter().flatten());
            std::fs::write(
                std::path::Path::new(&dir).join(format!("small-{w}x{h}.ppm")),
                out,
            )
            .expect("written");
        }
        // The panel alone, close up, at each of the dot's colours (2026-12-22): a rate that is
        // good, fair and poor, with and without frame generation, one under the other.
        for h in [720u32, 1080, 1440, 2160] {
            let strips: Vec<_> = [(144.0, 2), (60.0, 0), (47.0, 2), (28.0, 0)]
                .into_iter()
                .map(|(fps, generation)| {
                    let s = Snapshot {
                        fps,
                        frame_ms: 1000.0 / fps,
                        low1_fps: fps * 0.8,
                        generation: (generation, false),
                        screen_fps: fps * 1.9,
                        counted: true,
                        height: h,
                    };
                    let mut canvas = small::paint(&s, h);
                    super::super::mud::card_under(&mut canvas.px, canvas.w, canvas.h, canvas.k);
                    (canvas.w, canvas.h, straight(&canvas.px))
                })
                .collect();
            let gap = 16u32;
            let w = strips.iter().map(|s| s.0).max().unwrap_or(0) + 2 * gap;
            let high = gap + strips.iter().map(|s| s.1 + gap).sum::<u32>();
            let mut px = vec![[70u8, 80, 90]; (w * high) as usize];
            let mut y0 = gap;
            for (sw, sh, shown) in &strips {
                for y in 0..*sh {
                    for x in 0..*sw {
                        let [r, g, b, a] = shown[(y * sw + x) as usize];
                        let d = &mut px[((y0 + y) * w + gap + x) as usize];
                        let mix = |o: u8, c: u8| ((u32::from(c) * u32::from(a) + u32::from(o) * (255 - u32::from(a))) / 255) as u8;
                        *d = [mix(d[0], r), mix(d[1], g), mix(d[2], b)];
                    }
                }
                y0 += sh + gap;
            }
            let mut out = format!("P6 {w} {high} 255\n").into_bytes();
            out.extend(px.iter().flatten());
            std::fs::write(std::path::Path::new(&dir).join(format!("small-close-{h}.ppm")), out).expect("written");
        }
    }
}
