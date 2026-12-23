//! How the panels at the output's edges move (2026-12-22): F3's card in its corner, F5's specs,
//! the pipelines' progress. They came and went from one present to the next and jumped from size to
//! size; now each slides in from its own edge and out again, F3's card unrolls from one size to the
//! next and moves aside for F5's, and the line in its graph runs on at every present.
//!
//! The panels are painted as they were, four times a second at the most; what is here only says
//! where their pictures stand at a present, and the card draws them there (`super::stage`). At
//! rest that is one picture in its place, as before.
//!
//! That a performance display slides in and grows from size to size on springs is LARP More
//! Better's (v0.8.1, commit 82a3657, GPL-3.0-or-later, `crates/larp-ingame-ui/src/{shell,paint}.rs`,
//! whose HUD drops in by 14 pixels and whose box morphs). No code was copied.

use std::time::{Duration, Instant};

use super::spring::{Kind, Spring};
use super::stage::{Pane, Part, Piece, Plot, Rect};

/// Coming in (that display's own spring), going, and from one size or place to another.
const COME: Kind = (380.0, 0.90);
const GO: Kind = (620.0, 1.0);
const GROW: Kind = (420.0, 0.92);
/// The opacity is the way in times this: solid when it is 40 % in.
const OPAQUE: f32 = 2.5;
/// How long the picture of the size before is seen over the new one's.
const MIX: Duration = Duration::from_millis(150);
/// How solid the cards are painted, about: what a size's picture fades in by ([`Pose::now`]).
const CARD: f32 = 0.85;

/// Which end of an axis a panel is held at: it grows away from there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Hold {
    Start,
    Middle,
    End,
}

/// Where a panel stands at rest: which ends it is held at, the point there, and which way it is
/// out of sight.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Stand {
    pub(super) hold: (Hold, Hold),
    pub(super) at: (f32, f32),
    /// From its place to out of sight, in pixels.
    pub(super) away: (f32, f32),
}

/// A panel at one present.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Pose {
    /// How far in it is: 0 out of sight, 1 in its place.
    pub(super) out: f32,
    /// The point it is held at, and the size it is shown at.
    pub(super) at: (f32, f32),
    pub(super) boxed: (f32, f32),
    /// How much is left of the picture of the size before.
    pub(super) before: f32,
}

impl Pose {
    /// How strong the picture of the size now is, under what is left of the one before: as much as
    /// keeps the two together as solid as one of them, so that the game does not shine through in
    /// the middle of the change.
    pub(super) fn now(&self) -> f32 {
        ((1.0 - (1.0 - CARD) / (1.0 - CARD * self.before)) / CARD).clamp(0.0, 1.0)
    }
}

/// A panel's motion, from present to present.
pub(super) struct Glide {
    out: Spring,
    at: [Spring; 2],
    boxed: [Spring; 2],
    hold: (Hold, Hold),
    changed: Option<Instant>,
}

impl Glide {
    /// Out of sight, on its way to nowhere.
    pub(super) fn new(stand: &Stand, size: (f32, f32), now: Instant) -> Glide {
        let spring = |v: f32, kind| Spring::at(v, kind, 0.4, now);
        Glide {
            out: Spring::at(0.0, COME, 0.002, now),
            at: [spring(stand.at.0, GROW), spring(stand.at.1, GROW)],
            boxed: [spring(size.0, GROW), spring(size.1, GROW)],
            hold: stand.hold,
            changed: None,
        }
    }

    /// The picture is one of another size from `now` on: the one before is seen a moment longer.
    pub(super) fn swapped(&mut self, now: Instant) {
        self.changed = Some(now);
    }

    /// Whether the picture of the size before is still seen.
    pub(super) fn mixing(&self, now: Instant) -> bool {
        self.changed.is_some_and(|at| now.saturating_duration_since(at) < MIX)
    }

    /// Where it is at `now`, on its way in (`wanted`) or out; none once it is out of sight and
    /// not wanted. `moves`: with motion, else everything is at its end at once.
    pub(super) fn step(&mut self, wanted: bool, stand: &Stand, size: (f32, f32), moves: bool, now: Instant) -> Option<Pose> {
        let seen = self.out.value(now) > 0.002;
        // (Held at another corner, or not seen: there is no way from the place before.)
        if !moves || !seen || self.hold != stand.hold {
            self.hold = stand.hold;
            for (spring, to) in self.at.iter_mut().chain(&mut self.boxed).zip([stand.at.0, stand.at.1, size.0, size.1]) {
                spring.jump(to, now);
            }
            if !moves || !seen {
                self.changed = None;
            }
        } else {
            for (spring, to) in self.at.iter_mut().chain(&mut self.boxed).zip([stand.at.0, stand.at.1, size.0, size.1]) {
                spring.aim(to, now);
            }
        }
        let to = if wanted { 1.0 } else { 0.0 };
        if moves {
            self.out.aim_as(if wanted { COME } else { GO }, to, now);
        } else {
            self.out.jump(to, now);
        }
        let out = self.out.value(now).max(0.0);
        if !wanted && out <= 0.002 {
            return None;
        }
        let before = match self.changed {
            Some(at) if self.mixing(now) => {
                let t = now.saturating_duration_since(at).as_secs_f32() / MIX.as_secs_f32();
                (1.0 - t) * (1.0 - t)
            }
            _ => 0.0,
        };
        let whole = |s: &Spring| if s.moving(now) { s.value(now).round() } else { s.target() };
        Some(Pose {
            out,
            at: (self.at[0].value(now), self.at[1].value(now)),
            boxed: (whole(&self.boxed[0]).max(1.0), whole(&self.boxed[1]).max(1.0)),
            before,
        })
    }
}

/// Along one axis, the parts of a picture `size` long that are shown in a box `boxed` long: from,
/// to, and where from the box's start. A box shorter than the picture shows what is next to the
/// end it is held at, and at its other end the last `lip` of the picture, so that it always has
/// an edge of its own.
fn slices(size: f32, boxed: f32, hold: Hold, lip: f32) -> Vec<(f32, f32, f32)> {
    if boxed >= size {
        let at = match hold {
            Hold::Start => 0.0,
            Hold::Middle => ((boxed - size) / 2.0).round(),
            Hold::End => boxed - size,
        };
        return vec![(0.0, size, at)];
    }
    let lip = lip.min((boxed / 2.0).floor());
    match hold {
        Hold::Start => vec![(0.0, boxed - lip, 0.0), (size - lip, size, boxed - lip)],
        Hold::End => vec![(0.0, lip, 0.0), (size - boxed + lip, size, lip)],
        Hold::Middle => {
            let half = (boxed / 2.0).floor();
            vec![(0.0, half, 0.0), (size - boxed + half, size, half)]
        }
    }
}

/// A panel's box at `pose` on the output.
pub(super) fn frame(stand: &Stand, pose: &Pose) -> Rect {
    let start = |hold, at: f32, long: f32| match hold {
        Hold::Start => at,
        Hold::Middle => at - long / 2.0,
        Hold::End => at - long,
    };
    let left = 1.0 - pose.out;
    let x = start(stand.hold.0, pose.at.0, pose.boxed.0) + stand.away.0 * left;
    let y = start(stand.hold.1, pose.at.1, pose.boxed.1) + stand.away.1 * left;
    [x, y, x + pose.boxed.0, y + pose.boxed.1]
}

/// How solid a panel is at `pose`.
fn solid(pose: &Pose) -> f32 {
    (pose.out * OPAQUE).clamp(0.0, 1.0)
}

/// The soft shadow under a panel `radius` round, on an output whose pixels are `k` to one of a
/// 1080 high one's.
pub(super) fn shadow(stand: &Stand, pose: &Pose, radius: f32, k: f32, clip: Rect) -> Part {
    Part::Pane(Pane { frame: frame(stand, pose), radius, clip, alpha: solid(pose), dim: 1.0, shadow: (16.0 * k, 0.34), blur: false })
}

/// A picture of `size` at `pose`, at `alpha` of its strength: one piece at rest, up to four while
/// its box is smaller than it is.
pub(super) fn pieces(size: (f32, f32), stand: &Stand, pose: &Pose, lip: f32, alpha: f32, clip: Rect) -> Vec<Part> {
    let b = frame(stand, pose);
    let (across, down) = (slices(size.0, pose.boxed.0, stand.hold.0, lip), slices(size.1, pose.boxed.1, stand.hold.1, lip));
    // (Pieces that meet stand on whole pixels, so that no line is seen between them.)
    let split = across.len() + down.len() > 2;
    let place = |v: f32| if split { v.round() } else { v };
    let (x, y) = (place(b[0]), place(b[1]));
    let mut out = Vec::with_capacity(4);
    for &(y0, y1, ty) in &down {
        for &(x0, x1, tx) in &across {
            if x1 > x0 && y1 > y0 {
                out.push(Part::Piece(Piece { of: 0, from: [x0, y0, x1, y1], to: [x + tx, y + ty], by: 1.0, clip, alpha: solid(pose) * alpha }));
            }
        }
    }
    out
}

/// The picture's own line, `plot` with its place on the picture, at `pose` and at `alpha` as the
/// picture: it stays where the picture has it and is cut where the box is.
pub(super) fn line(plot: &Plot, size: (f32, f32), stand: &Stand, pose: &Pose, alpha: f32, clip: Rect) -> Part {
    let b = frame(stand, pose);
    let at = |hold, from: f32, boxed: f32, size: f32| match hold {
        Hold::Start => from,
        Hold::Middle => from + ((boxed - size) / 2.0).round(),
        Hold::End => from + boxed - size,
    };
    let by = [at(stand.hold.0, b[0], pose.boxed.0, size.0), at(stand.hold.1, b[1], pose.boxed.1, size.1)];
    Part::Plot(Plot { clip, ..*plot }).moved(by).within(b).faded(solid(pose) * alpha)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    /// F3's card at the top right of 1920 x 1080.
    fn right() -> Stand {
        Stand { hold: (Hold::End, Hold::Start), at: (1906.0, 14.0), away: (314.0, 0.0) }
    }

    const CLIP: Rect = [0.0, 0.0, 1920.0, 1080.0];

    #[test]
    fn a_panel_slides_in_from_its_edge_and_out_again() {
        let t0 = Instant::now();
        let (stand, size) = (right(), (300.0, 400.0));
        let mut g = Glide::new(&stand, size, t0);
        let first = g.step(true, &stand, size, true, t0).expect("on its way");
        assert!(first.out < 0.01, "out of sight at first");
        let mut last = frame(&stand, &first)[0];
        assert!(last > 1900.0);
        for i in 1..12 {
            let p = g.step(true, &stand, size, true, t0 + ms(i * 16)).expect("on its way");
            let x = frame(&stand, &p)[0];
            assert!(x < last, "further in at every present");
            last = x;
        }
        let there = g.step(true, &stand, size, true, t0 + ms(900)).expect("there");
        assert_eq!((there.out, frame(&stand, &there)), (1.0, [1606.0, 14.0, 1906.0, 414.0]));
        assert_eq!(pieces(size, &stand, &there, 14.0, 1.0, CLIP).len(), 1, "one piece at rest");
        // Not wanted: gone within a quarter of a second, and then it says so.
        assert!(g.step(false, &stand, size, true, t0 + ms(900)).is_some());
        assert!(g.step(false, &stand, size, true, t0 + ms(960)).is_some_and(|p| p.out < 0.9));
        assert!(g.step(false, &stand, size, true, t0 + ms(1500)).is_none());
        // Without motion it is there and gone at once.
        let mut g = Glide::new(&stand, size, t0);
        assert_eq!(g.step(true, &stand, size, false, t0).map(|p| p.out), Some(1.0));
        assert!(g.step(false, &stand, size, false, t0 + ms(1)).is_none());
    }

    #[test]
    fn a_larger_size_unrolls_away_from_the_corner() {
        let t0 = Instant::now();
        let stand = right();
        let (small, large) = ((260.0, 40.0), (300.0, 400.0));
        let mut g = Glide::new(&stand, small, t0);
        g.step(true, &stand, small, true, t0);
        g.step(true, &stand, small, true, t0 + ms(900));
        let t = t0 + ms(1000);
        g.swapped(t);
        let p = g.step(true, &stand, large, true, t).expect("shown");
        assert_eq!((p.boxed, p.before), (small, 1.0), "it starts as large as it was");
        assert!(p.now() < 1e-3, "nothing of the new picture yet");
        // As solid all the way as one card.
        for before in [1.0, 0.7, 0.4, 0.1, 0.0] {
            let both = 1.0 - (1.0 - CARD * before) * (1.0 - CARD * Pose { before, ..p }.now());
            assert!((both - CARD).abs() < 1e-3, "{before}: {both}");
        }
        let p = g.step(true, &stand, large, true, t + ms(60)).expect("shown");
        assert!(p.boxed.1 > 60.0 && p.boxed.1 < 390.0 && p.before < 0.6, "{p:?}");
        let b = frame(&stand, &p);
        assert_eq!((b[1], b[2]), (14.0, 1906.0), "held at its corner");
        // What is shown fills the box without a gap, each part from its place in the picture.
        let parts = pieces(large, &stand, &p, 14.0, 1.0, CLIP);
        assert_eq!(parts.len(), 4);
        let mut area = 0.0;
        for part in &parts {
            let Part::Piece(q) = part else { panic!("a piece") };
            let (w, h) = (q.from[2] - q.from[0], q.from[3] - q.from[1]);
            assert!(q.from[0] >= 0.0 && q.from[2] <= large.0 && q.from[3] <= large.1);
            assert!(q.to[0] >= b[0] - 0.5 && q.to[0] + w <= b[2] + 0.5 && q.to[1] + h <= b[3] + 0.5, "{q:?} in {b:?}");
            area += w * h;
        }
        assert_eq!(area, p.boxed.0 * p.boxed.1);
        let p = g.step(true, &stand, large, true, t + ms(900)).expect("shown");
        assert_eq!((p.boxed, p.before), (large, 0.0));
    }

    #[test]
    fn a_line_stays_on_its_picture_and_is_cut_with_the_box() {
        let stand = right();
        let plot = Plot { frame: [40.0, 100.0, 280.0, 170.0], clip: CLIP, alpha: 1.0, across: 120.0, range: (0.0, 33.4), spike: 25.0, line: [1.0; 4], hot: [1.0; 4], width: 1.0 };
        let pose = Pose { out: 1.0, at: stand.at, boxed: (300.0, 130.0), before: 0.0 };
        let Part::Plot(p) = line(&plot, (300.0, 400.0), &stand, &pose, 1.0, CLIP) else { panic!("a line") };
        assert_eq!(p.frame, [1646.0, 114.0, 1886.0, 184.0]);
        assert_eq!(p.clip, [1606.0, 14.0, 1906.0, 144.0]);
        // Held at the bottom, the picture hangs from there.
        let low = Stand { hold: (Hold::Start, Hold::End), at: (14.0, 1066.0), away: (-314.0, 0.0) };
        let pose = Pose { at: low.at, ..pose };
        let Part::Plot(p) = line(&plot, (300.0, 400.0), &low, &pose, 1.0, CLIP) else { panic!("a line") };
        assert_eq!(p.frame, [54.0, 766.0, 294.0, 836.0]);
        assert_eq!(p.clip, [14.0, 936.0, 314.0, 1066.0]);
    }

    /// F3's card on its way in, from size to size and out again, drawn by the stage as at a
    /// present and written as pictures where `CMAC_PANEL_PICTURES` says.
    #[test]
    fn the_card_in_motion_in_pictures() {
        let Some(dir) = std::env::var_os("CMAC_PANEL_PICTURES") else { return };
        let dir = std::path::Path::new(&dir);
        let Some(mut card) = super::super::stage::proof::Proof::new() else { return };
        const W: u32 = 1280;
        const H: u32 = 720;
        let behind: Vec<[u8; 4]> = (0..W * H)
            .map(|i| {
                let (x, y) = (i % W, i / W);
                let v = if (x / 40 + y / 40) % 2 == 0 { 150 } else { 96 };
                [v, (y * 190 / H) as u8 + 40, (x * 160 / W) as u8 + 70, 255]
            })
            .collect();
        let samples = super::super::card::tests::samples();
        let of = |name: &str| samples.iter().find(|s| s.0 == name).map(|s| s.1.clone()).expect("a sample");
        // (Two of its sizes: the medium panel, and the large one.)
        let (medium, large) = (of("fg-off"), of("large"));
        let times: Vec<f32> = medium.times.iter().copied().cycle().take(242).collect();
        let painted = |c: &super::super::card::Card| super::super::card::paint_for(c, H, true);
        let ((mw, mh, mpx), mline) = painted(&medium);
        let ((lw, lh, lpx), lline) = painted(&large);
        let clip = [0.0, 0.0, W as f32, H as f32];
        let stand = |w: u32| Stand { hold: (Hold::End, Hold::Start), at: (W as f32 - 11.0, 11.0), away: (w as f32 + 35.0, 0.0) };
        let k = H as f32 / 1080.0;
        type Shown<'a> = ((u32, u32), &'a [[u8; 4]], Option<Plot>);
        let mut shot = |name: &str, now: Shown, before: Option<Shown>, pose: &Pose| {
            let (size, at) = ((now.0.0 as f32, now.0.1 as f32), stand(now.0.0));
            let mut parts = vec![shadow(&at, pose, 12.0 * k, k, clip)];
            parts.extend(pieces(size, &at, pose, 14.0 * k, pose.now(), clip));
            parts.extend(now.2.map(|p| line(&p, size, &at, pose, pose.now(), clip)));
            let mut out = card.parts((W, H), &behind, &parts, (now.0, now.1), (&times, 0.4)).expect("drawn");
            if let Some(b) = before.filter(|_| pose.before > 0.0) {
                let was = (b.0.0 as f32, b.0.1 as f32);
                let mut parts = pieces(was, &at, pose, 14.0 * k, pose.before, clip);
                parts.extend(b.2.map(|p| line(&p, was, &at, pose, pose.before, clip)));
                out = card.parts((W, H), &out, &parts, (b.0, b.1), (&times, 0.4)).expect("drawn");
            }
            super::super::mud::tests::write_over_stripes(&dir.join(format!("glide-{name}.bmp")), &[(W, H, out)]);
        };
        let m: Shown = ((mw, mh), &mpx, mline);
        let l: Shown = ((lw, lh), &lpx, lline);
        let float = |s: &Shown| (s.0.0 as f32, s.0.1 as f32);
        let t0 = Instant::now();
        let mut g = Glide::new(&stand(mw), float(&m), t0);
        for at in [0u64, 40, 80, 120, 200, 900] {
            let p = g.step(true, &stand(mw), float(&m), true, t0 + ms(at)).expect("shown");
            shot(&format!("in-{at:03}"), m, None, &p);
        }
        let t = t0 + ms(1000);
        g.swapped(t);
        for at in [0u64, 40, 80, 120, 200, 900] {
            let p = g.step(true, &stand(lw), float(&l), true, t + ms(at)).expect("shown");
            shot(&format!("grow-{at:03}"), l, Some(m), &p);
        }
        let t = t0 + ms(3000);
        g.swapped(t);
        for at in [0u64, 40, 80, 120, 200, 900] {
            let p = g.step(true, &stand(mw), float(&m), true, t + ms(at)).expect("shown");
            shot(&format!("shrink-{at:03}"), m, Some(l), &p);
        }
        let t = t0 + ms(5000);
        for at in [0u64, 30, 60, 90] {
            if let Some(p) = g.step(false, &stand(mw), float(&m), true, t + ms(at)) {
                shot(&format!("out-{at:03}"), m, None, &p);
            }
        }
    }

    #[test]
    fn a_picture_smaller_than_its_box_stands_at_the_end_it_is_held_at() {
        assert_eq!(slices(100.0, 160.0, Hold::Start, 10.0), [(0.0, 100.0, 0.0)]);
        assert_eq!(slices(100.0, 160.0, Hold::End, 10.0), [(0.0, 100.0, 60.0)]);
        assert_eq!(slices(100.0, 160.0, Hold::Middle, 10.0), [(0.0, 100.0, 30.0)]);
        assert_eq!(slices(100.0, 60.0, Hold::Start, 10.0), [(0.0, 50.0, 0.0), (90.0, 100.0, 50.0)]);
        assert_eq!(slices(100.0, 60.0, Hold::End, 10.0), [(0.0, 10.0, 0.0), (50.0, 100.0, 10.0)]);
        assert_eq!(slices(100.0, 60.0, Hold::Middle, 10.0), [(0.0, 30.0, 0.0), (70.0, 100.0, 30.0)]);
    }
}
