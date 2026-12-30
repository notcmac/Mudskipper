//! Where the parts of the sheet's pictures stand at one present, back to front (2026-12-22): the
//! menu's two drawers, the word of a change between them, what glides over them, and the
//! achievements' page, which slides in over the first drawer and has the second one's place for
//! its card. Nothing is painted here; the card (the graphics card) draws the parts.

use std::sync::Arc;
use std::time::Instant;

use cmac_gpu::overlay::stage::{Ink, Pane, Part, Piece, Plot, Shape};
use mudskipper_menu::input::{Hits, Rect};

use super::anim::{self, Spring};
use super::canvas::{Rgb, themed};
use super::draw::{self, Side};
use super::{Sheet, card_out, place};

fn ink(rgb: Rgb, a: f32) -> Ink {
    let rgb = themed(rgb);
    [f32::from(rgb.0) / 255.0, f32::from(rgb.1) / 255.0, f32::from(rgb.2) / 255.0, a]
}

/// The line of frame times: rose, and its spikes amber, as F3's.
const ROSE: Rgb = (255, 112, 166);
const AMBER: Rgb = (255, 198, 96);

const NONE: Ink = [0.0; 4];
/// How strong a drawer's shadow is.
const SHADOW: f32 = 0.46;
/// How far a page over the menu's own dims it as it slides in.
const UNDER: f32 = 0.5;
/// The card at a glance is gone at this much of its way to the opened one.
const GLANCE_GONE: f32 = 0.32;

/// The pictures as the stage counts them.
pub(super) const MENU: usize = 0;
pub(super) const PAGE: usize = 1;
pub(super) const MEDAL: usize = 2;

/// Of `boxes` the smallest that `p` is in: what a mouse there can use.
fn under<'a>(boxes: impl Iterator<Item = &'a Rect>, p: (f32, f32)) -> Option<Rect> {
    boxes.filter(|b| b.contains(p.0, p.1)).min_by(|a, b| ((a.x1 - a.x0) * (a.y1 - a.y0)).total_cmp(&((b.x1 - b.x0) * (b.y1 - b.y0)))).copied()
}

fn boxes(hits: &Hits) -> impl Iterator<Item = &Rect> {
    hits.tabs.iter().map(|h| &h.0).chain(hits.rows.iter().map(|h| &h.0)).chain(hits.buttons.iter().map(|h| &h.0)).chain(hits.arrows.iter().map(|h| &h.0))
}

/// What lies on the second drawer, from the lowest up.
struct Layer {
    of: usize,
    from: [f32; 4],
    /// How much of what is under it it covers.
    strong: f32,
}

/// How solid each of `strong` (from the lowest up; the lowest is all there) is to be drawn, of its
/// own picture's solidity `solid`, so that all of them together are as solid as one: a crossfade
/// of glass over glass that does not flicker.
fn shares(solid: f32, strong: &[f32]) -> Vec<f32> {
    let mut total = solid;
    let mut out = vec![0.0; strong.len()];
    for i in (0..strong.len()).rev() {
        let own = total * if i == 0 { 1.0 } else { strong[i].clamp(0.0, 1.0) };
        out[i] = own / solid.max(1e-3);
        total = if own < 0.9999 { (1.0 - (1.0 - total) / (1.0 - own)).max(0.0) } else { 0.0 };
    }
    out
}

/// How far the card has gone over from the menu's details to the achievements' with the page `page`
/// of its way in: quicker than the page, so that two texts lie over each other for a moment only.
fn crossed(page: f32) -> f32 {
    let t = ((page - 0.12) / 0.5).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

impl Sheet {
    /// Sends the page and its card where they belong: in once there is a picture of them, out when
    /// the page was left.
    fn turn(&mut self, now: Instant) {
        let (Some(b), Some(m)) = (self.book.as_ref(), &mut self.motion) else { return };
        if !b.open {
            // (With the menu's own picture there to be seen under it.)
            if self.face.given() {
                m.page.aim_as(anim::LEAVE, 0.0, now);
            }
        } else if b.face.given() {
            m.page.aim_as(anim::OPEN, 1.0, now);
        }
        match b.front() {
            // (Its medal comes a moment after its words the first time: the card waits for it.)
            Some(draw::awards::Front::Detail) if b.open => {
                if b.struck() {
                    m.wide.aim_as(anim::CARD, 1.0, now);
                }
            }
            _ => m.wide.aim_as(anim::LEAVE, 0.0, now),
        }
    }

    /// The parts of the pictures as they stand at `now`.
    #[allow(clippy::too_many_lines)]
    pub(super) fn parts(&mut self, now: Instant) -> Vec<Part> {
        let mut out = Vec::with_capacity(24);
        if self.closing.is_none() {
            self.turn(now);
        }
        let (Some(scene), Some(m)) = (self.scene.clone(), &mut self.motion) else { return out };
        // (Where a picture is of another size of output, it is about to be painted again: the
        // parts are placed for the one in front, and the other one waits.)
        let paged = self.book.as_ref().is_some_and(|b| b.open);
        let (own, over) = (self.painted.as_ref().filter(|_| self.face.given()), self.book.as_ref().filter(|b| b.face.given()));
        let sizes = (own.map(|p| p.2), over.and_then(|b| b.painted.as_ref()).map(|p| p.2));
        let Some(g) = (if paged && m.page.value(now) > 0.5 { sizes.1.or(sizes.0) } else { sizes.0.or(sizes.1) }) else { return out };
        let k = g.k;
        let menu = own.filter(|p| p.2.k == k);
        let book = over.filter(|b| b.painted.as_ref().is_some_and(|p| p.2.k == k));
        let scene = menu.map_or(scene, |p| Arc::clone(&p.0));
        if !m.begun {
            m.begun = true;
            m.open.aim(1.0, now);
            m.card_after = m.card_after.map(|_| now + anim::CARD_AFTER);
        }
        if m.card_after.is_some_and(|t| now >= t) {
            m.card_after = None;
            m.card.aim_as(anim::CARD, 1.0, now);
        }
        let all = [0.0, 0.0, self.output.0 as f32, self.output.1 as f32];
        let (open, card) = (m.open.value(now), m.card.value(now).max(0.0));
        let page = if book.is_some() { m.page.value(now).clamp(0.0, 1.0) } else { 0.0 };
        let wide = if book.is_some() { m.wide.value(now).clamp(0.0, 1.0) } else { 0.0 };

        // The second drawer: as wide as what is on it.
        let (small, large) = (g.details(), draw::awards::open(g));
        let (small_w, large_w) = (small[2] - small[0], large[2] - large[0]);
        let card_w = (small_w + (large_w - small_w) * wide).round();
        let at = place::place(g, self.output, scene.side, open, card, card_w);
        let blur = scene.view.see > 0;
        let glass = |frame: [f32; 4], radius: f32, clip: [f32; 4], alpha: f32, shadow: f32| {
            Part::Pane(Pane { frame, radius, clip, alpha, dim: 0.94, shadow: (30.0 * k, shadow), blur })
        };
        let piece = |of: usize, from: [f32; 4], to: [f32; 2], clip: [f32; 4], alpha: f32| Part::Piece(Piece { of, from, to, by: 1.0, clip, alpha });
        if card > 0.002 {
            let alpha = at.alpha * (card * 3.0).min(1.0);
            let [x, y] = at.card;
            let frame = [x, y, x + card_w, y + small[3] - small[1]];
            out.push(glass(frame, draw::CARD_CORNER * k, at.behind, alpha, SHADOW));
            // The menu's details, over them one opened, over that the one picked at a glance.
            let mut layers: Vec<Layer> = Vec::with_capacity(3);
            let mine = page < 0.999 && menu.is_some() && (page < 0.001 || card_out(&scene));
            if mine {
                layers.push(Layer { of: MENU, from: small, strong: 1.0 });
            }
            if page >= 0.001 {
                let over = if mine { crossed(page) } else { 1.0 };
                if wide > 0.0 {
                    layers.push(Layer { of: PAGE, from: large, strong: over });
                }
                if wide < GLANCE_GONE {
                    layers.push(Layer { of: PAGE, from: small, strong: over * (1.0 - wide / GLANCE_GONE) });
                }
            }
            let solid = 1.0 - f32::from(scene.view.see.min(99)) / 100.0;
            // (Their edges stay with the frame's while it is on its way.)
            let edge = (20.0 * k).round();
            let end = x + card_w;
            // The one narrower than the card stands in its middle: at its sides there is only
            // what lies under it, and that is all there there.
            let middle = |l: &Layer| {
                let own = l.from[2] - l.from[0];
                let left = x + ((card_w - own) / 2.0).floor() + edge;
                (own < card_w).then(|| (left, left + own - 2.0 * edge))
            };
            let columns = match layers.iter().find_map(middle) {
                Some((a, b)) => vec![(x, a), (a, b), (b, end)],
                None => vec![(x, end)],
            };
            for (a, b) in columns {
                let here: Vec<&Layer> = layers.iter().filter(|l| middle(l).is_none_or(|m| m == (a, b))).collect();
                let strong: Vec<f32> = here.iter().map(|l| l.strong).collect();
                let clip = |from: f32, to: f32| [at.behind[0].max(a).max(from), at.behind[1], at.behind[2].min(b).min(to), at.behind[3]];
                let mut put = |of: usize, from: [f32; 4], to: f32, clip: [f32; 4], alpha: f32| {
                    if clip[0] < clip[2] {
                        out.push(piece(of, from, [to, y], clip, alpha));
                    }
                };
                for (l, share) in here.iter().zip(shares(solid, &strong)) {
                    let (own, alpha) = (l.from[2] - l.from[0], alpha * share);
                    if own == card_w {
                        put(l.of, l.from, x, clip(x, end), alpha);
                        continue;
                    }
                    let from = [l.from[0] + edge, l.from[1], l.from[2] - edge, l.from[3]];
                    put(l.of, from, x + ((card_w - own) / 2.0).floor() + edge, clip(x + edge, end - edge), alpha);
                    if own > card_w {
                        put(l.of, [l.from[0], l.from[1], l.from[0] + edge, l.from[3]], x, clip(x, x + edge), alpha);
                        put(l.of, [l.from[2] - edge, l.from[1], l.from[2], l.from[3]], end - edge, clip(end - edge, end), alpha);
                    }
                }
            }            // The medal grows from its place on the card into the opened one's.
            if let Some(b) = book.filter(|b| wide > 0.002 && b.medal.given()) {
                let n = draw::awards::medal_size(g) as f32;
                let (from, to) = (draw::awards::MEDAL_AT.0, draw::awards::MEDAL_AT.1);
                let own = draw::awards::MEDAL_SMALL + (1.0 - draw::awards::MEDAL_SMALL) * wide;
                let by = own * b.moves.pop.value(now);
                let (cx, cy) = (x + card_w / 2.0, y + (from + (to - from) * wide) * k);
                let mut to = [cx - n * by / 2.0, cy - n * by / 2.0];
                if by == 1.0 && card == 1.0 {
                    to = to.map(f32::round);
                }
                let alpha = alpha * if mine { crossed(page) } else { 1.0 };
                out.push(Part::Piece(Piece { of: MEDAL, from: [0.0, 0.0, n, n], to, by, clip: at.behind, alpha }));
            }
        }
        // The pill of a change, over them, out from behind the first drawer too: in the column
        // beside it, however wide the card is.
        if let (Some(t), Some(shown)) = (&m.toast, menu.and_then(|p| p.1.toast.as_ref())) {
            let drop = t.drop.value(now).max(0.0);
            let from = g.pill_room();
            let full = place::place(g, self.output, scene.side, open, drop, small_w);
            let to = [at.main[0] + full.card[0] - full.main[0], at.main[1]];
            let alpha = at.alpha * (drop * 3.0).min(1.0);
            let b = draw::pill_box(g, scene.side, shown);
            let frame = [b[0] - from[0] + to[0], b[1] + to[1], b[2] - from[0] + to[0], b[3] + to[1]];
            out.push(Part::Pane(Pane { frame, radius: (b[3] - b[1]) / 2.0, clip: at.behind, alpha, dim: 1.0, shadow: (18.0 * k, 0.5), blur: false }));
            out.push(piece(MENU, from, to, at.behind, alpha));
        }

        let main = g.main();
        let framed = |to: [f32; 2]| [to[0], to[1], to[0] + main[2], to[1] + main[3]];
        // A box of a first drawer that stands at `to`, in reference pixels, on the output.
        let on = |to: [f32; 2], b: [f32; 4]| [to[0] + b[0] * k, to[1] + b[1] * k, to[0] + b[2] * k, to[1] + b[3] * k];
        let flat = |frame: [f32; 4], alpha: f32| Shape {
            frame,
            radius: 0.0,
            clip: frame,
            alpha,
            fill: [NONE; 2],
            down: false,
            line: NONE,
            width: 0.0,
            glow: NONE,
            reach: 0.0,
        };
        // The page or filter shown: its marker and the bar at its left.
        let marker = |out: &mut Vec<Part>, to: [f32; 2], (tile, bar): ([f32; 4], [f32; 4]), alpha: f32| {
            let flat = flat(framed(to), alpha);
            out.push(Part::Shape(Shape {
                frame: on(to, tile),
                radius: draw::RADIUS * k,
                fill: [ink(draw::SNOW, 0.115), ink(draw::SNOW, 0.045)],
                line: ink(draw::SNOW, 0.13),
                width: 1.0,
                ..flat
            }));
            out.push(Part::Shape(Shape { frame: on(to, bar), radius: 2.2 * k, fill: [ink(draw::WARM, 1.0), ink(draw::FOCUS, 1.0)], down: true, ..flat }));
        };
        // The focus outline.
        let outline = |out: &mut Vec<Part>, to: [f32; 2], ring: &[Spring; 4], by: (f32, f32), alpha: f32| {
            let r = [0, 1, 2, 3].map(|i| ring[i].value(now));
            let b = on(to, [r[0] + by.0, r[1] + by.1, r[2] + by.0, r[3] + by.1]);
            out.push(Part::Shape(Shape {
                // (At rest on whole pixels: its line is as fine as the hairlines beside it.)
                frame: if ring.iter().any(|s| s.moving(now)) { b } else { b.map(f32::round) },
                radius: draw::RADIUS * k,
                fill: [ink(draw::FOCUS, 0.20), ink(draw::FOCUS, 0.07)],
                line: ink(draw::FOCUS, 1.0),
                width: (2.0 * k).max(1.5),
                glow: ink(draw::FOCUS, 0.36),
                reach: 13.0 * k,
                ..flat(framed(to), alpha)
            }));
        };
        // The light under the pointer: over the page that has the mouse.
        let still = self.closing.is_none() && !m.open.moving(now) && (!paged || page > 0.99);
        let lights = self.pointer.filter(|_| still).and_then(|p| match book.filter(|_| paged) {
            Some(b) => under(b.boxes(), p),
            None => under(boxes(&self.hits), p),
        });
        match lights {
            Some(b) => {
                let to = [b.x0, b.y0, b.x1, b.y1];
                match &mut m.hover {
                    Some(h) if m.hover_on.value(now) > 0.05 => (0..4).for_each(|i| h[i].aim(to[i], now)),
                    _ => m.hover = Some(to.map(|v| Spring::at(v, anim::HOVER, 0.05, now))),
                }
                m.hover_on.aim(1.0, now);
            }
            None => m.hover_on.aim(0.0, now),
        }
        let lit = m.hover_on.value(now);
        let hover = m.hover.as_ref().filter(|_| lit > 0.004).map(|h| {
            Part::Shape(Shape {
                radius: 9.0 * k,
                clip: all,
                fill: [ink(draw::SNOW, 0.07); 2],
                line: ink(draw::SNOW, 0.20),
                width: 1.0,
                ..flat([h[0].value(now), h[1].value(now), h[2].value(now), h[3].value(now)], at.alpha * lit)
            })
        });

        // The menu's first drawer, until the page lies over all of it.
        if let Some((_, pose, _)) = menu.filter(|_| page < 1.0) {
            let to = at.main;
            out.push(glass(framed(to), draw::CORNER * k, all, at.alpha, SHADOW * (1.0 - page)));
            out.push(piece(MENU, main, to, all, at.alpha));
            if scene.view.ask.is_none() {
                marker(&mut out, to, draw::marker(scene.view.pages.len(), m.tab.value(now)), at.alpha);
                if let Some(l) = pose.live {
                    out.push(Part::Plot(Plot {
                        frame: on(to, draw::graph()),
                        clip: framed(to),
                        alpha: at.alpha,
                        across: 90.0,
                        range: (0.0, l.top),
                        spike: l.spike,
                        line: ink(ROSE, 0.95),
                        hot: ink(AMBER, 1.0),
                        width: (1.6 * k).max(1.2),
                    }));
                }
            }
            out.extend(hover.filter(|_| !paged));
            let strong = m.ring_on.value(now);
            if strong > 0.004 {
                let by = m.nudged(now).map_or((0.0, 0.0), |b| (b.1, b.2));
                outline(&mut out, to, &m.ring, by, at.alpha * strong);
            }
            if page > 0.001 {
                // Further back while the page is over it.
                let dark = ink(draw::NIGHT, UNDER * page);
                out.push(Part::Shape(Shape { radius: draw::CORNER * k, fill: [dark; 2], ..flat(framed(to), at.alpha) }));
            }
        }
        // The page, from the edge the menu itself came from.
        if let Some(b) = book.filter(|_| page > 0.001) {
            let away = 1.0 - page;
            let margin = (draw::MARGIN * k).round();
            let (to, alpha) = match scene.side {
                Side::Right => ([at.main[0] + away * (main[2] + margin), at.main[1]], at.alpha),
                Side::Left => ([at.main[0] - away * (main[2] + margin), at.main[1]], at.alpha),
                Side::Centre => ([at.main[0], at.main[1] + away * anim::OPEN_RISE * k], at.alpha * (page * anim::OPEN_OPAQUE).min(1.0)),
            };
            out.push(glass(framed(to), draw::CORNER * k, all, alpha, SHADOW * (page * 1.6).min(1.0)));
            out.push(piece(PAGE, main, to, all, alpha));
            marker(&mut out, to, draw::awards::marker(b.moves.tab.value(now)), alpha);
            out.extend(hover.filter(|_| paged));
            let strong = b.moves.ring_on.value(now);
            if strong > 0.004 {
                outline(&mut out, to, &b.moves.ring, (0.0, 0.0), alpha * strong);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Glass over glass on its way from one picture to the other is as solid as either.
    #[test]
    fn a_crossfade_keeps_its_solidity() {
        for solid in [0.2f32, 0.6, 0.94, 1.0] {
            for i in 0..=20 {
                let t = i as f32 / 20.0;
                for strong in [vec![1.0, t], vec![1.0, t, t * 0.5], vec![1.0]] {
                    let through: f32 = shares(solid, &strong).iter().map(|s| 1.0 - s * solid).product();
                    assert!((1.0 - through - solid).abs() < 0.003, "{solid} {strong:?}: {}", 1.0 - through);
                }
            }
            let under = shares(solid, &[1.0, 0.0]);
            assert!((under[0] - 1.0).abs() < 1e-3 && under[1] == 0.0, "{under:?}");
            let over = shares(solid, &[1.0, 1.0]);
            assert!(over[0] < 0.01 && (over[1] - 1.0).abs() < 1e-3, "{over:?}");
        }
    }
}