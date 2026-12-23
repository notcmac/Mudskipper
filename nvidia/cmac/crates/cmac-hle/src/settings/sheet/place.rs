//! Where the menu's two drawers stand on the output at one instant (2026-12-22).
//!
//! The first drawer (the pages and the list) pulls out from the output's edge, and the second
//! (what the row picked does, its values) from behind the first, on the side the game shows on.
//! LARP More Better v0.8.1's drawer is the first of the two (commit 82a3657, GPL-3.0-or-later,
//! `crates/larp-ingame-ui/src/paint.rs`: at the right edge, the output's height less a margin,
//! its way in the drawer's width and the margin, its opacity its spring times 2.5, on a spring of
//! stiffness 380 and damping 0.90). Those numbers are its; the code, the second drawer and the
//! two other sides are Mudskipper's.

use super::anim;
use super::draw::{CARD_TOP, GAP, Geo, MARGIN, Side};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Place {
    /// Where the first drawer's top left corner stands on the output, in pixels.
    pub(super) main: [f32; 2],
    /// Where the second one's does.
    pub(super) card: [f32; 2],
    /// Where the second one shows: what is behind the first does not.
    pub(super) behind: [f32; 4],
    /// How strongly the menu shows.
    pub(super) alpha: f32,
}

/// The drawers for an output `w` x `h`: the menu `open` this far (0 to 1, a little more while its
/// spring swings past) and the second drawer, `card_w` pixels wide, `out` that far.
pub(super) fn place(g: Geo, (w, h): (u32, u32), side: Side, open: f32, out: f32, card_w: f32) -> Place {
    let (w, h) = (w as f32, h as f32);
    let main_w = g.main()[2];
    let gap = (GAP * g.k).round();
    let margin = (MARGIN * g.k).round();
    let top = ((h - g.main()[3]) / 2.0).round();
    let away = 1.0 - open.min(1.02);
    let alpha = (open * anim::OPEN_OPAQUE).clamp(0.0, 1.0);
    let (x, y) = match side {
        Side::Right => ((w - margin - main_w).round() + away * (main_w + margin), top),
        Side::Left => (margin - away * (main_w + margin), top),
        Side::Centre => {
            // Alone in the middle, and moved over to make room as the second one comes.
            let alone = ((w - main_w) / 2.0).round();
            let pair = ((w - main_w - gap - card_w) / 2.0).round().max(0.0);
            (alone + (pair - alone) * out, top + away * anim::OPEN_RISE * g.k)
        }
    };
    let way = (gap + card_w) * out;
    let (card_x, behind) = if side == Side::Right {
        (x - way, [0.0, 0.0, x, h])
    } else {
        (x + main_w - card_w + way, [x + main_w, 0.0, w, h])
    };
    Place { main: [x, y], card: [card_x, y + (CARD_TOP * g.k).round()], behind, alpha }
}

#[cfg(test)]
mod tests {
    use super::super::draw::MAIN_W;
    use super::*;

    fn geo(w: u32, h: u32) -> Geo {
        Geo { k: (w as f32 / 1920.0).min(h as f32 / 1080.0), text: 1.0, chinese: false }
    }

    #[test]
    fn the_drawers_stand_whole_on_every_output() {
        for (w, h) in [(1280, 720), (1366, 768), (1600, 1200), (1920, 1080), (2560, 1080), (2560, 1440), (3440, 1440), (3840, 2160)] {
            let g = geo(w, h);
            let card = g.details();
            let card_w = card[2] - card[0];
            let opened = super::super::draw::awards::open(g);
            for (side, card_w) in [Side::Right, Side::Left, Side::Centre].into_iter().flat_map(|s| [(s, card_w), (s, opened[2] - opened[0])]) {
                let p = place(g, (w, h), side, 1.0, 1.0, card_w);
                let what = format!("{side:?} at {w}x{h}, {card_w} wide: {p:?}");
                // On whole pixels, so that text at rest is as sharp as it was painted.
                assert!(p.main.iter().chain(&p.card).all(|v| v.fract() == 0.0), "{what}");
                assert!(p.main[0] >= 0.0 && p.main[0] + g.main()[2] <= w as f32 && p.main[1] >= 0.0, "{what}");
                assert!(p.card[0] >= 0.0 && p.card[0] + card_w <= w as f32, "{what}");
                assert_eq!(p.alpha, 1.0);
                // Beside one another, never over one another.
                let beside = p.card[0] + card_w <= p.main[0] || p.card[0] >= p.main[0] + g.main()[2];
                assert!(beside, "{what}");
                // And the second one shows whole there.
                assert!(p.behind[0] <= p.card[0] && p.behind[2] >= p.card[0] + card_w, "{what}");
                // The two together stay the first drawer's height.
                assert!((p.card[1] + card[3] - card[1] - (p.main[1] + g.main()[3])).abs() <= 1.0, "{what}");
            }
        }
    }

    #[test]
    fn it_pulls_out_from_the_edge_and_the_details_from_behind_it() {
        let (w, h) = (1920, 1080);
        let g = geo(w, h);
        let place = |g, output, side, open, out| super::place(g, output, side, open, out, g.details()[2] - g.details()[0]);
        let shut = place(g, (w, h), Side::Right, 0.0, 0.0);
        assert!(shut.main[0] >= w as f32, "past the right edge: {shut:?}");
        assert_eq!(shut.alpha, 0.0);
        let shut = place(g, (w, h), Side::Left, 0.0, 0.0);
        assert!(shut.main[0] + MAIN_W <= 0.0, "past the left edge: {shut:?}");
        let mut last = f32::MAX;
        for i in 0..=10 {
            let p = place(g, (w, h), Side::Right, i as f32 / 10.0, 0.0);
            assert!(p.main[0] < last);
            last = p.main[0];
        }
        // Not out: all of it is behind the first drawer.
        for side in [Side::Right, Side::Left, Side::Centre] {
            let p = place(g, (w, h), side, 1.0, 0.0);
            let card_w = g.details()[2] - g.details()[0];
            let shows = p.behind[2].min(p.card[0] + card_w) - p.behind[0].max(p.card[0]);
            assert!(shows <= 0.0, "{side:?}: {shows}");
        }
        // In the middle the first drawer stands alone until the second comes.
        let alone = place(g, (w, h), Side::Centre, 1.0, 0.0);
        assert!((alone.main[0] + MAIN_W / 2.0 - 960.0).abs() < 1.0);
        // A spring that swings a little past its place does not pull it off the edge by much.
        assert!(place(g, (w, h), Side::Right, 1.02, 0.0).main[0] > alone.main[0]);
        assert!((place(g, (w, h), Side::Right, 1.5, 0.0).main[0] - place(g, (w, h), Side::Right, 1.02, 0.0).main[0]).abs() < 0.01);
    }
}
