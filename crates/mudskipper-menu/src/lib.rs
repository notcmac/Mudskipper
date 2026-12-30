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

// 2026-12-22: the game's achievements, their store and their lists, for the NVIDIA
// engine's F1 menu and the launcher.
pub mod achievements;
// 2026-12-28: AMD-only defaults the engine decides and the launcher shows (saved tuning in play).
pub mod amd_defaults;
pub mod badge;
// 2026-12-19: add-on data packs, listed and planned for the launcher and
// both engines' file layers.
pub mod addon_data;
pub mod fields;
// 2026-12-30: the logo in the launcher's skins, for its window and for cmac's loading picture.
pub mod fish;
pub mod hud;
pub mod font;
pub mod i18n;
pub mod input;
pub mod keys;
// 2026-12-22: another port's graphics presets, for the launcher and cmac's F1.
pub mod lmb_presets;
// 2026-12-26: Off on the left and On on the right, for the launcher and cmac's F1.
pub mod order;
pub mod paint;
pub mod raster;
pub mod rows;
// 2026-12-18: shared F1 panel for both full-viewport and cropped uploads.
pub mod side;
// 2026-12-30: the launcher's skins, for the launcher and for cmac's menus and panels.
pub mod skins;
pub mod store;
pub mod view;
