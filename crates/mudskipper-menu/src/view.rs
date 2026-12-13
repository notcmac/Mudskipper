//! The menu's picture as data: the tabs, lines, help and words of one
//! frame, read from an engine's state under its lock so that the painter
//! needs nothing of the engine.
//!
//! Moved here from cmac's `cmac-hle` `settings\look.rs` on 2026-12-07 (plan
//! UI-1), unchanged but for the `pub` marks and the switch words, so that
//! Mudskipper's menu can draw the same picture.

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
    /// digits (2026-12-12 evening, the user: "no frame rate cap that can be
    /// set by user in display under cap frame rate ... a input box").
    Input(bool),
}

/// A line of the list as it is laid out.
#[derive(Clone, PartialEq)]
pub enum Line {
    Heading(String),
    Row { label: String, value: String, values: Vec<String>, control: Control, dim: bool, pending: bool },
    /// Figures over time as bars, with the latest one's text (the Performance
    /// tab's tiles; 2026-12-07, plan UI-4). Not picked by the keys.
    Graph { label: String, value: String, points: Vec<f32> },
}

/// What the picture shows, read from the state under its lock, so that the
/// painting (at the present) needs nothing of it. Compared, so that an engine
/// paints again only when it changed (2026-12-07, plan UI-5).
#[derive(Clone, PartialEq)]
pub struct View {
    pub chinese: bool,
    pub title: String,
    /// The small tag after the title: which engine runs ("NVIDIA engine").
    pub engine: String,
    pub tabs: Vec<String>,
    pub tab: usize,
    pub lines: Vec<Line>,
    pub picked: usize,
    pub help_title: String,
    pub help_text: String,
    pub options: Vec<(String, bool)>,
    /// The option the cursor is on while a value is chosen from the list.
    pub choosing: Option<usize>,
    pub notes: Vec<String>,
    pub foot_note: Option<String>,
    pub pad: bool,
    pub ask_reset: bool,
    pub see: u8,
    /// The text's own scale (letters and button prompts, not the layout).
    pub text: f32,
    pub words: Words,
}

/// The look's own words in the language shown.
#[derive(Clone, PartialEq)]
pub struct Words {
    pub options: String,
    pub buttons: [(String, char); 5],
    pub reset_title: String,
    pub reset_text: String,
    pub yes: String,
    pub no: String,
    /// A switch's two words, "On" and "Off" in the language shown (2026-12-07,
    /// UI-1: the painter read them from cmac's catalog before).
    pub on: String,
    pub off: String,
}
