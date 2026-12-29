//! `slides_allowed` (interfaces §1.12, L17). Skeleton: never consulted while every switch is off.

use super::Config;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Gate {
    Open = 0,
    CameraCut = 1,
    CameraJump = 2,
    NoVelocityPass = 3,
    Paused = 4,
    FastReal = 5,
    Remaking = 6,
    Unfocused = 7,
    MemoryOff = 8,
    NoPicture = 9,
}

pub(crate) struct GateInputs {
    pub cut_pass_says_cut: bool,
    pub jump: Option<(f32, f32)>,
    pub velocity_seen: bool,
    pub sim_step_us: Option<u32>,
    pub real_interval: std::time::Duration,
    pub refresh: f32,
    pub remaking: bool,
    pub focused: bool,
    pub memory_ok: bool,
    pub picture: bool,
}

/// Pure, tested. Skeleton: `Open` (only reached under `on()`, which the skeleton never is).
pub(crate) fn slides_allowed(g: &GateInputs, cfg: &Config) -> Gate {
    Gate::Open
}

/// Counts per gate; 1016 every 5 s (pack_u16x4 of the counts in two words + frames).
pub(crate) fn count(g: Gate) {}
