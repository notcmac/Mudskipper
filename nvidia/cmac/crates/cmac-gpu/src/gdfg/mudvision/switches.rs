//! Every `CMAC_AMD_MUDVISION_*` read, [`on`], [`Config`] (interfaces §1.2, L01). Skeleton: every switch reads off.

pub(crate) const MASTER: &str = "CMAC_AMD_MUDVISION";
pub(crate) const STAMPS: &str = "CMAC_AMD_MUDVISION_STAMPS";
pub(crate) const PROBE: &str = "CMAC_AMD_MUDVISION_PROBE";
pub(crate) const CAMLEAD: &str = "CMAC_AMD_MUDVISION_CAMLEAD";
pub(crate) const QUEUE: &str = "CMAC_AMD_MUDVISION_QUEUE";
pub(crate) const LATENCY: &str = "CMAC_AMD_MUDVISION_LATENCY";
pub(crate) const BUFFERS: &str = "CMAC_AMD_MUDVISION_BUFFERS";
pub(crate) const WAITABLE: &str = "CMAC_AMD_MUDVISION_WAITABLE";
pub(crate) const CUT: &str = "CMAC_AMD_MUDVISION_CUT";
pub(crate) const FRAC: &str = "CMAC_AMD_MUDVISION_FRAC";
pub(crate) const ANTILAG: &str = "CMAC_AMD_MUDVISION_ANTILAG";
pub(crate) const SLIDES: &str = "CMAC_AMD_MUDVISION_SLIDES";
pub(crate) const SLIDE1: &str = "CMAC_AMD_MUDVISION_SLIDE1";
pub(crate) const SIMSTEP: &str = "CMAC_AMD_MUDVISION_SIMSTEP";
pub(crate) const LATE: &str = "CMAC_AMD_MUDVISION_LATE";
pub(crate) const JUMP: &str = "CMAC_AMD_MUDVISION_JUMP";
pub(crate) const SHADOW: &str = "CMAC_AMD_MUDVISION_SHADOW";
pub(crate) const SHADOW_MASK: &str = "CMAC_AMD_MUDVISION_SHADOW_MASK";
pub(crate) const REFLECT: &str = "CMAC_AMD_MUDVISION_REFLECT";
pub(crate) const FILL: &str = "CMAC_AMD_MUDVISION_FILL";
pub(crate) const INPUT_CAM: &str = "CMAC_AMD_MUDVISION_INPUT_CAM";
pub(crate) const LOWMEM: &str = "CMAC_AMD_MUDVISION_LOWMEM";
pub(crate) const CAPTURE: &str = "CMAC_AMD_MUDVISION_CAPTURE";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SlideQueue {
    Present,
    Compute,
    Graphics,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ProbeOn {
    Off,
    Present,
    Compute,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Frac {
    Record,
    Fence,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AntiLag {
    Plain,
    Marks,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Slides {
    Auto,
    /// 1..=4.
    Fixed(u8),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Slide1 {
    Gap,
    Camera,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SimSource {
    Tick,
    Hook,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LowMem {
    Auto,
    Off,
    On,
}

/// Everything read once (the first call after the host device exists; before it, `hwinfo::amd_card`).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Config {
    pub master: bool,
    pub stamps: bool,
    pub probe: ProbeOn,
    pub camlead: bool,
    pub queue: SlideQueue,
    pub latency: u32,
    pub buffers: u32,
    pub waitable: bool,
    pub cut: bool,
    pub frac: Frac,
    pub antilag: AntiLag,
    pub slides: Slides,
    pub slide1: Slide1,
    pub sim: SimSource,
    pub late: bool,
    pub jump_m: f32,
    pub shadow: bool,
    pub shadow_mask: bool,
    pub reflect: bool,
    pub fill: bool,
    pub input_cam: bool,
    pub lowmem: LowMem,
    pub capture: u32,
}

/// Every switch off (the master off, so the "1 under the master" ones off too).
const OFF: Config = Config {
    master: false,
    stamps: false,
    probe: ProbeOn::Off,
    camlead: false,
    queue: SlideQueue::Present,
    latency: 8,
    buffers: 6,
    waitable: false,
    cut: false,
    frac: Frac::Record,
    antilag: AntiLag::Plain,
    slides: Slides::Auto,
    slide1: Slide1::Gap,
    sim: SimSource::Tick,
    late: false,
    jump_m: 8.0,
    shadow: false,
    shadow_mask: false,
    reflect: false,
    fill: false,
    input_cam: false,
    lowmem: LowMem::Auto,
    capture: 0,
};

/// Pure parse (tests): each value from its raw text, and the AMD gate. Skeleton: all off.
pub(crate) fn config_for(get: impl Fn(&str) -> Option<String>, amd: bool) -> Config {
    OFF
}

/// `config_for(env, amd_speed::amd())`, once. Skeleton: all off.
pub(crate) fn config() -> &'static Config {
    &OFF
}

/// The master: asked for, an AMD card, and the generator is GDFG. One atomic load after the first call.
/// `memory::allowed()` can turn it off later (auto-off): `on()` then returns false from the next frame.
pub(crate) fn on() -> bool {
    false
}

/// Any M0 measuring switch is on (STAMPS, PROBE, CAMLEAD), with or without the master.
pub(crate) fn measuring() -> bool {
    false
}

/// What the phase words need: `on() || config().stamps`. Called by `cardzones::phased()` / `phases_named()`.
pub(crate) fn wants_phases() -> bool {
    false
}

/// Slide cap from the menu's count (`dlssfg::asked()`; 2x → 1 ... 5x → 4), overridden by SLIDES. Skeleton: 0.
pub(crate) fn slide_cap(menu_count: u32) -> u8 {
    0
}

/// The menu's "Mud-Vision" choice (interfaces §1.16, L20): asks for the master before the switches are read.
/// Skeleton: nothing.
pub(crate) fn ask(on: bool) {}
