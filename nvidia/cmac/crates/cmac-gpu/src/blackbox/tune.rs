//! The self-tuning and leaner-shader events for the black box (the learning plan's Systems B and
//! C, 2026-12-23): 862-869 and 875-881, recorded as thin calls over the pure builders of
//! `mudskipper_blackbox::payload::learning` (`TuningChoice`, `TuningReject`, `ConstSpecialize`,
//! `LdsAutoTrim`, `TuningSession`, `TuningCheck`, `ConstGuard`, `TuningSafety`,
//! `TuneTranslate`, `TuneSiblings`, `TuneSlot`, `TuningCheckCost`, `TuningDuel`,
//! `TuningDuelDrops`, `TuningConfirm`).
//!
//! A skeleton made by the black-box registry lane (wave 0) so later lanes add their recorders
//! here without touching `blackbox.rs`. Event 860's new `shader_opt` bits (41-55) and the `why`
//! words are the constants of `mudskipper_blackbox::detect::submit_shape`; engine code uses
//! them, never literals. No event here fires on a card whose part is off.
