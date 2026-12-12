//! The menu's mouse and key help for both engines (plan UI-4 and UI-9, made
//! 2026-12-07): where the painter put each tab, row, arrow, slider and foot
//! button ([`Hits`], filled by [`crate::paint::paint_hits`]), what a point
//! of the picture is on ([`Hits::at`]), the wheel's move over the rows and
//! the held keys' repeat (350 ms, then every 90 ms).
//!
//! Each engine maps a click on what [`Hits::at`] answers to the action its
//! keys already do (a tab turns the tab, an arrow steps the value, a button
//! presses its key), so a mouse needs no actions of its own. Cmac's menu and
//! Mudskipper's (UI-5) take these in with their input code.

use crate::view::Line;

/// A rectangle of the picture, in its pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

impl Rect {
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x0 && x < self.x1 && y >= self.y0 && y < self.y1
    }
}

/// What a point of the picture is on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hit {
    /// A tab, by its place.
    Tab(usize),
    /// A row, by its place among the view's lines.
    Row(usize),
    /// A row's left (false) or right (true) arrow.
    Arrow { line: usize, right: bool },
    /// A number row's slider, at `at` from 0 (its left end) to 1.
    Track { line: usize, at: f32 },
    /// A foot button, by its place among the view's buttons.
    Button(usize),
    Nothing,
}

/// Where the painter put what a mouse can use, in the picture's pixels.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Hits {
    pub tabs: Vec<(Rect, usize)>,
    pub rows: Vec<(Rect, usize)>,
    pub arrows: Vec<(Rect, usize, bool)>,
    pub tracks: Vec<(Rect, usize)>,
    pub buttons: Vec<(Rect, usize)>,
    /// The list's area, where the wheel scrolls.
    pub list: Option<Rect>,
}

impl Hits {
    /// What the point (`x`, `y`) is on: a button, a tab, an arrow, a
    /// slider, a row, in that order.
    pub fn at(&self, x: f32, y: f32) -> Hit {
        if let Some(&(_, i)) = self.buttons.iter().find(|(r, _)| r.contains(x, y)) {
            return Hit::Button(i);
        }
        if let Some(&(_, i)) = self.tabs.iter().find(|(r, _)| r.contains(x, y)) {
            return Hit::Tab(i);
        }
        if let Some(&(_, line, right)) = self.arrows.iter().find(|(r, _, _)| r.contains(x, y)) {
            return Hit::Arrow { line, right };
        }
        if let Some(&(r, line)) = self.tracks.iter().find(|(r, _)| r.contains(x, y)) {
            let at = ((x - r.x0) / (r.x1 - r.x0).max(1.0)).clamp(0.0, 1.0);
            return Hit::Track { line, at };
        }
        if let Some(&(_, i)) = self.rows.iter().find(|(r, _)| r.contains(x, y)) {
            return Hit::Row(i);
        }
        Hit::Nothing
    }

    /// Whether the point is over the list (the wheel moves the row picked).
    pub fn over_list(&self, x: f32, y: f32) -> bool {
        self.list.is_some_and(|r| r.contains(x, y))
    }
}

/// The row picked after the wheel turned `notches` (down positive) from
/// `picked`: one row a notch, headings and graphs passed over, kept within
/// the list.
pub fn wheel(lines: &[Line], picked: usize, notches: i32) -> usize {
    let rows: Vec<usize> = lines.iter().enumerate().filter(|(_, l)| matches!(l, Line::Row { .. })).map(|(i, _)| i).collect();
    if rows.is_empty() {
        return picked;
    }
    let at = rows.iter().position(|&i| i >= picked).unwrap_or(rows.len() - 1) as i64;
    let to = (at + i64::from(notches)).clamp(0, rows.len() as i64 - 1);
    rows[to as usize]
}

/// How long a held key waits before it repeats, and then between repeats
/// (plan UI-9: 350 ms, then 90 ms).
pub const REPEAT_FIRST_MS: u64 = 350;
pub const REPEAT_EVERY_MS: u64 = 90;

/// How many times a key held for `held_ms` has acted: once when pressed,
/// again at 350 ms, then every 90 ms. An engine acts when this grows from
/// one frame to the next.
pub fn presses(held_ms: u64) -> u64 {
    if held_ms < REPEAT_FIRST_MS { 1 } else { 2 + (held_ms - REPEAT_FIRST_MS) / REPEAT_EVERY_MS }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::Control;

    fn row() -> Line {
        Line::Row { label: "a".into(), value: "b".into(), values: vec![], control: Control::Choice, dim: false, pending: false }
    }

    #[test]
    fn a_point_finds_the_topmost_thing() {
        let r = |x0, y0, x1, y1| Rect { x0, y0, x1, y1 };
        let hits = Hits {
            tabs: vec![(r(0.0, 0.0, 50.0, 20.0), 0), (r(50.0, 0.0, 100.0, 20.0), 1)],
            rows: vec![(r(0.0, 30.0, 200.0, 60.0), 3)],
            arrows: vec![(r(150.0, 30.0, 170.0, 60.0), 3, false)],
            tracks: vec![(r(100.0, 30.0, 140.0, 60.0), 3)],
            buttons: vec![(r(0.0, 90.0, 40.0, 100.0), 4)],
            list: Some(r(0.0, 30.0, 200.0, 80.0)),
        };
        assert_eq!(hits.at(60.0, 10.0), Hit::Tab(1));
        assert_eq!(hits.at(160.0, 40.0), Hit::Arrow { line: 3, right: false });
        assert_eq!(hits.at(120.0, 40.0), Hit::Track { line: 3, at: 0.5 });
        assert_eq!(hits.at(10.0, 40.0), Hit::Row(3));
        assert_eq!(hits.at(10.0, 95.0), Hit::Button(4));
        assert_eq!(hits.at(300.0, 300.0), Hit::Nothing);
        assert!(hits.over_list(10.0, 70.0));
    }

    #[test]
    fn the_wheel_steps_over_headings_and_stops_at_the_ends() {
        let lines = vec![Line::Heading("h".into()), row(), row(), Line::Heading("h".into()), row()];
        assert_eq!(wheel(&lines, 1, 1), 2);
        assert_eq!(wheel(&lines, 2, 1), 4);
        assert_eq!(wheel(&lines, 4, 3), 4);
        assert_eq!(wheel(&lines, 4, -5), 1);
    }

    #[test]
    fn a_held_key_repeats_after_350_ms_then_every_90() {
        assert_eq!(presses(0), 1);
        assert_eq!(presses(349), 1);
        assert_eq!(presses(350), 2);
        assert_eq!(presses(439), 2);
        assert_eq!(presses(440), 3);
    }
}
