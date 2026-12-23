//! The output sizes the launcher offers ([`OUTPUTS`]): their shapes, what a
//! size asks of the card, and where black bars stand on this screen
//! (vodka v0.9.0's grouped sizes, skuza-oss/vodka, GPL-3.0-or-later;
//! 2026-12-22). The first four places are as they were before; the rest
//! play on cmac only (`nvidia/cmac` `output_budget.rs`), and Mudskipper's
//! engine is given the game's own size inside them.

use super::choices::OUTPUTS;

/// The places every engine takes: the game's own, 1080p, 1440p and 4K.
pub(super) const EVERY_ENGINE: usize = 4;

/// The shapes the sizes are grouped by, each with its sides.
pub(super) const SHAPES: [(&str, u32, u32); 6] =
    [("16:9", 16, 9), ("16:10", 16, 10), ("21:9", 21, 9), ("32:9", 32, 9), ("3:2", 3, 2), ("4:3", 4, 3)];

/// The size at `output` (a place in [`OUTPUTS`]); `None` for the game's own.
pub(super) fn size(output: usize) -> Option<(u32, u32)> {
    let (w, h) = OUTPUTS.get(output)?.0.split_once('x')?;
    Some((w.parse().ok()?, h.parse().ok()?))
}

/// How a message names the size at `output`: "4K", "1440p", else its sides.
pub(super) fn name(output: usize) -> String {
    match size(output) {
        None | Some((3840, 2160)) => "4K".to_owned(),
        Some((_, h)) if output < EVERY_ENGINE => format!("{h}p"),
        Some((w, h)) => format!("{w} \u{d7} {h}"),
    }
}

/// The lines of a 16:9 picture of as many pixels (a size of that shape: its
/// own height), 4K's for the game's own: what the memory figures count by.
pub(super) fn lines(output: usize) -> u32 {
    let Some((w, h)) = size(output) else { return 2160 };
    if u64::from(w) * 9 == u64::from(h) * 16 {
        return h;
    }
    (f64::from(w) * f64::from(h) * 9.0 / 16.0).sqrt().round() as u32
}

/// The place of the size a step below `output`, of the same shape where
/// there is one, else the game's own at or under it. The place itself: none
/// is smaller. (1080p stays the least, as before.)
pub(super) fn a_step_down(output: usize) -> usize {
    match output {
        // (The game's own output is 4K: one down from it is 1440p.)
        0 => 2,
        1..EVERY_ENGINE => (output - 1).max(1),
        _ => {
            let now = lines(output);
            let shape = size(output).and_then(|(w, h)| shape_of(w, h));
            let smaller = |at: &usize| lines(*at) < now && lines(*at) >= 1080;
            (EVERY_ENGINE..OUTPUTS.len())
                .filter(smaller)
                .filter(|&at| size(at).and_then(|(w, h)| shape_of(w, h)) == shape)
                .max_by_key(|&at| lines(at))
                .or_else(|| (1..EVERY_ENGINE).filter(smaller).max_by_key(|&at| lines(at)))
                .unwrap_or(output)
        }
    }
}

/// `output` where Mudskipper's engine plays: a size it does not take is the
/// largest of the game's own inside it.
pub(super) fn for_every_engine(output: usize) -> usize {
    if output < EVERY_ENGINE {
        return output;
    }
    let Some((w, h)) = size(output) else { return 0 };
    (1..EVERY_ENGINE).rev().find(|&at| size(at).is_some_and(|(x, y)| x <= w && y <= h)).unwrap_or(1)
}

/// The shape of a size, a place in [`SHAPES`]: within 3 % (rounded and wide
/// screens count); the widest for anything wider than 21:9 that is none.
pub(super) fn shape_of(w: u32, h: u32) -> Option<usize> {
    if w == 0 || h == 0 {
        return None;
    }
    SHAPES
        .iter()
        .position(|&(_, x, y)| {
            let (a, b) = (u64::from(w) * u64::from(y), u64::from(h) * u64::from(x));
            a.max(b) * 100 <= a.min(b) * 103
        })
        .or_else(|| (u64::from(w) * 9 > u64::from(h) * 22).then_some(3))
}

/// The places of the sizes of `shape` (all of them where `None`), the
/// largest first.
pub(super) fn of_shape(shape: Option<usize>) -> Vec<usize> {
    let mut at: Vec<usize> =
        (1..OUTPUTS.len()).filter(|&at| shape.is_none() || size(at).and_then(|(w, h)| shape_of(w, h)) == shape).collect();
    at.sort_by_key(|&at| std::cmp::Reverse(size(at).map_or(0, |(w, h)| u64::from(w) * u64::from(h))));
    at
}

/// Where a picture of `picture` stands on a screen of `screen`: the whole of
/// it shown, as large as fits. Its place on a screen of 10,000 by 10,000.
pub(super) fn on_screen(picture: (u32, u32), screen: (u32, u32)) -> [i32; 4] {
    let (pw, ph, sw, sh) = (f64::from(picture.0), f64::from(picture.1), f64::from(screen.0), f64::from(screen.1));
    let k = (sw / pw).min(sh / ph);
    let (w, h) = ((pw * k / sw * 10_000.0).round() as i32, (ph * k / sh * 10_000.0).round() as i32);
    [(10_000 - w) / 2, (10_000 - h) / 2, w, h]
}

/// Which bars stand beside a picture on a screen.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Bars {
    None,
    Sides,
    AboveAndBelow,
}

pub(super) fn bars(picture: (u32, u32), screen: (u32, u32)) -> Bars {
    let [x, y, ..] = on_screen(picture, screen);
    // (Under half a percent a side is no bar an eye finds: 1366x768.)
    if x > 50 {
        Bars::Sides
    } else if y > 50 {
        Bars::AboveAndBelow
    } else {
        Bars::None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(size: &str) -> usize {
        OUTPUTS.iter().position(|o| o.0 == size).unwrap_or_else(|| panic!("{size}"))
    }

    #[test]
    fn the_first_four_places_are_as_they_were() {
        assert_eq!(OUTPUTS[..EVERY_ENGINE].iter().map(|o| o.0).collect::<Vec<_>>(), ["", "1920x1080", "2560x1440", "3840x2160"]);
        assert_eq!(OUTPUTS.len(), 26);
        for (n, (key, name)) in OUTPUTS.iter().enumerate().skip(1) {
            assert_eq!(name.replace(" \u{d7} ", "x"), *key);
            assert!(size(n).and_then(|(w, h)| shape_of(w, h)).is_some(), "{key}");
        }
        assert_eq!((lines(0), lines(1), lines(2), lines(3)), (2160, 1080, 1440, 2160));
        assert_eq!((a_step_down(0), a_step_down(3), a_step_down(2), a_step_down(1)), (2, 2, 1, 1));
    }

    #[test]
    fn a_size_only_cmac_plays_has_the_games_own_inside_it() {
        assert_eq!(for_every_engine(at("2560x1600")), 2);
        assert_eq!(for_every_engine(at("5120x2160")), 3);
        assert_eq!(for_every_engine(at("1280x720")), 1);
        assert_eq!((0..EVERY_ENGINE).map(for_every_engine).collect::<Vec<_>>(), [0, 1, 2, 3]);
        assert_eq!(a_step_down(at("3840x2400")), at("2880x1800"));
        assert_eq!(a_step_down(at("5120x1440")), at("3840x1200"));
    }

    #[test]
    fn bars_stand_where_the_shapes_differ() {
        assert_eq!(bars((2560, 1440), (2560, 1440)), Bars::None);
        assert_eq!(bars((1920, 1080), (3840, 2160)), Bars::None);
        assert_eq!(bars((2560, 1440), (3440, 1440)), Bars::Sides);
        assert_eq!(bars((3440, 1440), (2560, 1440)), Bars::AboveAndBelow);
        assert_eq!(bars((1920, 1080), (1920, 1200)), Bars::AboveAndBelow);
        assert_eq!(of_shape(Some(1))[0], at("3840x2400"));
        assert_eq!(of_shape(None).len(), OUTPUTS.len() - 1);
    }
}