//! The output sizes the title runs at, their shapes, and what the title lists
//! itself. From vodka (skuza-oss/vodka, GPL-3.0-or-later) v0.9.0
//! `larp-game/src/settings.rs` (2026-12-22); the size list has 3840x1200 besides.

/// The sizes of the title's own display mode table (Xbox build 1.0.2.1,
/// +0x5a38910): the only ones it takes without edits of its code.
pub const TITLE_SIZES: [(u32, u32); 5] = [(3840, 2160), (2560, 1440), (1920, 1080), (1664, 936), (1280, 720)];

/// The wide sizes the layer draws natively, without the any-size edits
/// (`apps/cmac` `hooks::ultrawide_output`).
pub const NATIVE_WIDE: [(u32, u32); 3] = [(5120, 1440), (3440, 1440), (3840, 1200)];

/// Whether the title lists `size` itself ([`TITLE_SIZES`]).
pub fn title_lists(size: (u32, u32)) -> bool {
    TITLE_SIZES.contains(&size)
}

/// Whether `size` needs the any-size edits: neither the title's nor one of
/// the native wide ones.
pub fn needs_edits(size: (u32, u32)) -> bool {
    !title_lists(size) && !NATIVE_WIDE.contains(&size)
}

/// The largest of the title's own sizes inside `w`x`h`; the smallest of them
/// where none is.
pub fn listed_within(w: u32, h: u32) -> (u32, u32) {
    TITLE_SIZES.into_iter().find(|&(x, y)| x <= w && y <= h).unwrap_or((1280, 720))
}

/// A common shape of a screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Aspect {
    Wide16x9,
    Wide16x10,
    Ultra21x9,
    Super32x9,
    Photo3x2,
    Classic4x3,
}

impl Aspect {
    pub const ALL: [Aspect; 6] =
        [Aspect::Wide16x9, Aspect::Wide16x10, Aspect::Ultra21x9, Aspect::Super32x9, Aspect::Photo3x2, Aspect::Classic4x3];

    /// Its name, and its sides.
    pub fn name(self) -> &'static str {
        match self {
            Aspect::Wide16x9 => "16:9",
            Aspect::Wide16x10 => "16:10",
            Aspect::Ultra21x9 => "21:9",
            Aspect::Super32x9 => "32:9",
            Aspect::Photo3x2 => "3:2",
            Aspect::Classic4x3 => "4:3",
        }
    }

    fn sides(self) -> (u64, u64) {
        match self {
            Aspect::Wide16x9 => (16, 9),
            Aspect::Wide16x10 => (16, 10),
            Aspect::Ultra21x9 => (21, 9),
            Aspect::Super32x9 => (32, 9),
            Aspect::Photo3x2 => (3, 2),
            Aspect::Classic4x3 => (4, 3),
        }
    }
}

/// The common shape a size has, within 3 % (rounded and wide display modes
/// count: 3440x1440 is 21:9).
pub fn aspect_group(w: u32, h: u32) -> Option<Aspect> {
    if w == 0 || h == 0 {
        return None;
    }
    Aspect::ALL.into_iter().find(|a| {
        let (x, y) = a.sides();
        let (a, b) = (u64::from(w) * y, u64::from(h) * x);
        a.max(b) * 100 <= a.min(b) * 103
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{SETTINGS, size_of};

    #[test]
    fn every_size_of_the_row_has_a_shape_and_a_listed_size_inside_it() {
        let row = SETTINGS.iter().find(|s| s.key == "resolution").expect("the resolution row");
        assert_eq!(row.choices.len(), 25);
        for c in row.choices {
            let (w, h) = size_of(c.value);
            assert_eq!(c.text, format!("{w}x{h}"));
            assert!(aspect_group(w, h).is_some() || (w, h) == (3840, 1200), "{}", c.text);
            assert!(title_lists(listed_within(w, h)));
        }
        for size in TITLE_SIZES.into_iter().chain(NATIVE_WIDE) {
            assert!(row.choices.iter().any(|c| size_of(c.value) == size) && !needs_edits(size), "{size:?}");
        }
        assert!(needs_edits((2560, 1600)) && needs_edits((5120, 2160)));
        assert_eq!(listed_within(2560, 1600), (2560, 1440));
        assert_eq!(listed_within(1680, 1050), (1664, 936));
        assert_eq!(listed_within(800, 600), (1280, 720));
    }
}