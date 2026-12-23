//! Look and comfort, the part that is not drawn (2026-12-22): an open list
//! moved through by keyboard, the interface's size, a colour of the player's
//! own, and the search over everything the launcher can do.
//!
//! From vodka v0.9.0 (skuza-oss/vodka, GPL-3.0-or-later), written anew: the
//! list's keys follow `launcher/src/dropdown.ts` (8b2ad43), the size by itself
//! `launcher/src/scale.ts`. The window uses them since 2026-12-22: the open
//! lists' keys (`window::controls`), the interface size (`window::SIZE`), the
//! colour (`window::skin`), and the search, which Settings' own search box
//! takes to the launcher's pages and the profile's actions as well
//! (`window::settings::places_found`).

use std::time::{Duration, Instant};

/// A key an open list understands.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Key {
    Up,
    Down,
    Home,
    End,
    Enter,
    Escape,
    /// A letter, a digit or the space: the first name that starts with what
    /// is typed.
    Letter(char),
}

/// What a key did to an open list.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Did {
    /// The row to light and to scroll to (it may be the one lit before).
    Lit(usize),
    /// This row is chosen, and the list closes.
    Chose(usize),
    /// The list closes with nothing changed.
    Closed,
}

/// Where the keyboard is in an open list.
#[derive(Clone, Debug)]
pub(super) struct List {
    lit: usize,
    typed: String,
    at: Option<Instant>,
}

/// How long after a letter the next one goes on with the same word.
const WORD: Duration = Duration::from_millis(600);

impl List {
    /// Opened with the row `chosen` lit.
    pub(super) fn open(chosen: usize) -> List {
        List { lit: chosen, typed: String::new(), at: None }
    }

    pub(super) fn lit(&self) -> usize {
        self.lit
    }

    /// `key` at `now` in the list of `names`. Up and Down stop at the ends.
    /// The space chooses, unless it goes on with a word being typed.
    pub(super) fn press(&mut self, key: Key, names: &[&str], now: Instant) -> Did {
        let Some(last) = names.len().checked_sub(1) else { return Did::Closed };
        self.lit = self.lit.min(last);
        let going_on = !self.typed.is_empty() && self.at.is_some_and(|at| now.saturating_duration_since(at) <= WORD);
        if !going_on {
            self.typed.clear();
        }
        match key {
            Key::Escape => return Did::Closed,
            Key::Enter => return Did::Chose(self.lit),
            Key::Letter(' ') if !going_on => return Did::Chose(self.lit),
            Key::Up => self.lit = self.lit.saturating_sub(1),
            Key::Down => self.lit = (self.lit + 1).min(last),
            Key::Home => self.lit = 0,
            Key::End => self.lit = last,
            Key::Letter(letter) => {
                let letter: String = letter.to_lowercase().collect();
                // (The same letter again: the next name with it.)
                if self.typed == letter {
                    self.typed.clear();
                }
                self.typed.push_str(&letter);
                self.at = Some(now);
                // A first letter moves on from the row lit; more of them may
                // still be about it.
                let from = self.lit + usize::from(self.typed == letter);
                let found = (0..names.len()).map(|n| (from + n) % names.len()).find(|&n| names[n].to_lowercase().starts_with(&self.typed));
                self.lit = found.unwrap_or(self.lit);
                return Did::Lit(self.lit);
            }
        }
        self.typed.clear();
        Did::Lit(self.lit)
    }
}

/// The interface sizes offered, in percent; 0 is by the window ([`size_for`]).
pub(super) const SIZES: [u32; 6] = [0, 90, 100, 115, 130, 150];

/// The size to draw at, in percent: the player's `choice` of [`SIZES`], else
/// by the window's inner size in layout units against the size the pages are
/// made for (`made_for`): smaller down to 85, so that nothing is cut off, and
/// larger by a quarter of what there is more, at most 135, so that a big
/// window shows more and not only the same in large. In steps of 5.
pub(super) fn size_for(choice: u32, window: (f32, f32), made_for: (f32, f32)) -> u32 {
    if choice != 0 && SIZES.contains(&choice) {
        return choice;
    }
    let fit = (window.0 / made_for.0).min(window.1 / made_for.1);
    if !fit.is_finite() || fit <= 0.0 {
        return 100;
    }
    let wanted = if fit < 1.0 { fit } else { 1.0 + (fit - 1.0) * 0.25 };
    (wanted.clamp(0.85, 1.35) * 20.0).round() as u32 * 5
}

/// A colour as the player types it: `#f97316`, `f97316` or `#f71`.
pub(super) fn colour(text: &str) -> Option<[u8; 3]> {
    let digits = text.trim();
    let digits = digits.strip_prefix('#').unwrap_or(digits);
    let digits: Vec<u8> = digits.chars().map(|c| c.to_digit(16).map(|d| d as u8)).collect::<Option<_>>()?;
    match digits[..] {
        [r, g, b] => Some([r * 17, g * 17, b * 17]),
        [a, b, c, d, e, f] => Some([a * 16 + b, c * 16 + d, e * 16 + f]),
        _ => None,
    }
}

/// How well two colours are told apart (WCAG's contrast, 1 to 21).
pub(super) fn contrast(a: [u8; 3], b: [u8; 3]) -> f32 {
    let light = |c: [u8; 3]| {
        let part = |v: u8| {
            let v = f32::from(v) / 255.0;
            if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * part(c[0]) + 0.7152 * part(c[1]) + 0.0722 * part(c[2])
    };
    let (a, b) = (light(a), light(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// `wanted` made lighter or darker until it is seen on `ground` (a contrast
/// of 3, what WCAG asks of a control), and the colour of text on it. A colour
/// that is seen already stays as it was typed.
pub(super) fn accent_on(wanted: [u8; 3], ground: [u8; 3]) -> ([u8; 3], [u8; 3]) {
    const BLACK: [u8; 3] = [0; 3];
    const WHITE: [u8; 3] = [255; 3];
    let better = |on: [u8; 3]| if contrast(on, WHITE) > contrast(on, BLACK) { WHITE } else { BLACK };
    let to = better(ground);
    let mixed = |n: u16| -> [u8; 3] { std::array::from_fn(|i| ((u16::from(wanted[i]) * (20 - n) + u16::from(to[i]) * n) / 20) as u8) };
    let accent = (0..=20).map(mixed).find(|&c| contrast(c, ground) >= 3.0).unwrap_or(to);
    (accent, better(accent))
}

/// The places of `names` that fit what is typed, the best first: every word
/// typed must be in the name, and one that starts a word there counts more
/// than one inside it. Nothing typed: none.
pub(super) fn find(typed: &str, names: &[&str]) -> Vec<usize> {
    let typed = typed.to_lowercase();
    let wanted: Vec<&str> = typed.split_whitespace().collect();
    if wanted.is_empty() {
        return Vec::new();
    }
    let mut fits: Vec<(usize, usize, usize)> = names
        .iter()
        .enumerate()
        .filter_map(|(at, name)| {
            let name = name.to_lowercase();
            let words: Vec<&str> = name.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
            let mut away = usize::from(!name.starts_with(typed.trim()));
            for word in &wanted {
                away += match words.iter().position(|w| w.starts_with(word)) {
                    Some(0) => 0,
                    Some(_) => 1,
                    None if name.contains(word) => 4,
                    None => return None,
                };
            }
            Some((away, name.chars().count(), at))
        })
        .collect();
    fits.sort_unstable();
    fits.into_iter().map(|(.., at)| at).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAMES: [&str; 5] = ["Off", "DLSS Quality", "DLSS Balanced", "FSR 4", "Über"];

    #[test]
    fn a_list_is_moved_through_and_chosen_from_by_keyboard() {
        let now = Instant::now();
        let mut list = List::open(1);
        assert_eq!(list.press(Key::Down, &NAMES, now), Did::Lit(2));
        assert_eq!(list.press(Key::End, &NAMES, now), Did::Lit(4));
        assert_eq!(list.press(Key::Down, &NAMES, now), Did::Lit(4), "stops at the end");
        assert_eq!(list.press(Key::Home, &NAMES, now), Did::Lit(0));
        assert_eq!(list.press(Key::Up, &NAMES, now), Did::Lit(0));
        assert_eq!(list.press(Key::Enter, &NAMES, now), Did::Chose(0));
        assert_eq!(list.press(Key::Letter(' '), &NAMES, now), Did::Chose(0));
        assert_eq!(list.press(Key::Escape, &NAMES, now), Did::Closed);
        assert_eq!(List::open(9).press(Key::Enter, &NAMES, now), Did::Chose(4), "a row that is gone");
        assert_eq!(List::open(0).press(Key::Down, &[], now), Did::Closed);
    }

    #[test]
    fn typing_finds_the_name() {
        let now = Instant::now();
        let mut list = List::open(0);
        assert_eq!(list.press(Key::Letter('d'), &NAMES, now), Did::Lit(1));
        assert_eq!(list.press(Key::Letter('D'), &NAMES, now), Did::Lit(2), "the same letter: the next one");
        let later = now + Duration::from_secs(2);
        assert_eq!(list.press(Key::Letter('d'), &NAMES, later), Did::Lit(1), "and round again");
        for (letter, lit) in "lss b".chars().zip([1, 1, 1, 1, 2]) {
            assert_eq!(list.press(Key::Letter(letter), &NAMES, later), Did::Lit(lit), "{letter:?}");
        }
        assert_eq!(list.press(Key::Letter('ü'), &NAMES, later + WORD * 2), Did::Lit(4));
        assert_eq!(list.press(Key::Letter('x'), &NAMES, later + WORD * 4), Did::Lit(4), "nothing with it");
    }

    #[test]
    fn the_size_follows_the_window_unless_chosen() {
        let made = (1260.0, 760.0);
        assert_eq!(size_for(0, made, made), 100);
        assert_eq!(size_for(0, (2520.0, 1520.0), made), 125);
        assert_eq!(size_for(0, (9000.0, 9000.0), made), 135);
        assert_eq!(size_for(0, (1134.0, 760.0), made), 90);
        assert_eq!(size_for(0, (300.0, 200.0), made), 85);
        assert_eq!(size_for(0, (0.0, 0.0), made), 100);
        assert_eq!(size_for(150, (300.0, 200.0), made), 150);
        assert_eq!(size_for(777, made, made), 100, "none of those offered");
    }

    #[test]
    fn a_colour_of_ones_own_stays_readable() {
        assert_eq!(colour(" #F97316 "), Some([0xf9, 0x73, 0x16]));
        assert_eq!(colour("f71"), Some([0xff, 0x77, 0x11]));
        for bad in ["", "#", "#12", "#12345", "#12345g", "red", "+12345"] {
            assert_eq!(colour(bad), None, "{bad:?}");
        }
        assert!((contrast([0; 3], [255; 3]) - 21.0).abs() < 0.01);
        let dark = [0x0c, 0x0b, 0x0a];
        assert_eq!(accent_on([0xf9, 0x73, 0x16], dark), ([0xf9, 0x73, 0x16], [0; 3]), "seen already");
        for ground in [dark, [0xf7, 0xf6, 0xf3], [0x80; 3]] {
            for wanted in [ground, [0; 3], [255; 3], [0, 0, 255]] {
                let (accent, text) = accent_on(wanted, ground);
                assert!(contrast(accent, ground) >= 3.0, "{wanted:?} on {ground:?}");
                assert!(contrast(accent, text) >= 4.5, "text on {accent:?}");
            }
        }
    }

    #[test]
    fn the_search_wants_every_word_and_puts_the_nearest_first() {
        let names = ["Trim memory settings", "Copy diagnostics", "Settings", "Open the settings folder", "Set-up check", "DLSS Ray Reconstruction"];
        let found = |typed: &str| find(typed, &names).into_iter().map(|n| names[n]).collect::<Vec<_>>();
        assert_eq!(found("settings"), ["Settings", "Trim memory settings", "Open the settings folder"]);
        assert_eq!(found("FOLDER set"), ["Open the settings folder"]);
        assert_eq!(found("ray"), ["DLSS Ray Reconstruction"]);
        assert_eq!(found("nostic"), ["Copy diagnostics"]);
        assert!(found("  ").is_empty() && found("settings xyz").is_empty());
    }
}
