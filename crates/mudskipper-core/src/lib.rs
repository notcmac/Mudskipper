//! Shared plumbing for every Mudskipper crate and tool.
//!
//! * [`config`]: where the user's files live (never inside the repository).
//! * [`i18n`]: the display language of the F1 menu and the launcher.
//! * [`policy`]: the runtime half of rule #1, refusing to write
//!   game-derived data into the source tree.
//! * [`logging`]: one tracing setup for all binaries.
//! * [`last_words`]: what ends the process written down without allocating.
//! * [`names`]: the settings' old `VICTORY_*` names, still taken.

pub mod config;
// Denormal floats flushed on the title's threads (`MUD_DENORMALS`, 2026-12-13).
pub mod float_mode;
pub mod i18n;
pub mod last_words;
pub mod logging;
pub mod names;
pub mod policy;

pub use config::Config;
pub use policy::{PolicyError, ensure_outside_repo};
