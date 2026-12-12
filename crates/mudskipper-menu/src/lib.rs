//! One menu and overlay look for both engines (Mudskipper's and cmac's).
//!
//! Made 2026-12-07 as the plan's UI-1: cmac's menu picture (its view, painter
//! and GDI canvas), its overlay letters and the text widths moved here with no
//! visible change, so that Mudskipper's menu can draw the same picture. The
//! settings store (UI-2, the same day) is `store`, the shared row table and
//! the backends' trait (UI-3) `rows`. Mouse places, the wheel and the
//! keys' repeat (UI-4) are `input`, the one hotkey table
//! (UI-9) `keys`, the title's settings fields both engines offer (UI-6)
//! `fields`. The overlays' one look and places (UI-8b) are `hud`.

// The painter's shape helpers take a rectangle, a colour and a blend in one
// call, as in cmac, whose lints let that through; kept as moved (2026-12-07).
#![allow(clippy::too_many_arguments)]

pub mod fields;
pub mod hud;
pub mod font;
pub mod i18n;
pub mod input;
pub mod keys;
pub mod paint;
pub mod raster;
pub mod rows;
// The F1 menu's sidebar look, cmac's (the NVIDIA engine's) since 2026-12-09;
// Mudskipper's own menu keeps `paint`.
pub mod side;
// The mod menu's side panel, cmac's (the NVIDIA engine's) since 2026-12-09.
pub mod panel;
pub mod store;
pub mod view;
