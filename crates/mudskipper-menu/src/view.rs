//! What a row of the menu's picture shows at its right.
//!
//! Moved here from cmac's `cmac-hle` `settings\look.rs` on 2026-12-07 (plan
//! UI-1).

/// A row's control at the right of the list.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Control {
    /// Off or on, as a switch.
    Switch(bool),
    /// One of a list: the value, its place ("2 / 5") and both arrows.
    Choice,
    /// A number in fine steps: where its value is between the lowest (0)
    /// and the highest (1); the row's value is its text with the unit
    /// (2026-12-07, plan UI-4).
    Number(f32),
    /// A box a number is typed into: the row's value is what the box shows
    /// (the digits typed while it is typed, else the setting's text); `true`
    /// while it is typed, when its frame is lit and a caret follows the
    /// digits (2026-12-12 evening, for the frame rate cap).
    Input(bool),
}
