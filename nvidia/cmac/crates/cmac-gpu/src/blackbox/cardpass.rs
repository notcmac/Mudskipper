//! The card's time by pass for the black box (2026-12-22, lane bb2): the
//! stretches `crate::cardzones` sums with `CMAC_CARD_TIMES` on, put into the
//! AMD engine's families (`card_*_us`, `lane_speed_card_*_us`) by the
//! title's render phase they ran under, and the layer's own work and the
//! rest into its parts (`card_part`, event 305), so the report's bench
//! `passes_ms` fills in as it does for the AMD engine's `MUD_SHADER_COSTS`.
//!
//! What a pass is here: the title's render phases (`apps/cmac` `hooks.rs`,
//! `phase N: <name>`) by their names; the layer's own work (`layer: …`) is
//! `ours` whatever phase it ran in (and `rt_build` for the structure
//! builds, a part of ours, as in the AMD engine); the rest is every
//! stretch of the title's in no named pass.

use mudskipper_blackbox::Col;
use mudskipper_blackbox::schema::card_parts;

/// The passes: the column each fills (µs a frame, the window's mean).
pub(crate) const PASSES: [Col; 15] = [
    Col::SpeedCardCullUs,
    Col::CardGbufferUs,
    Col::SpeedCardShadowsUs,
    Col::SpeedCardTiledUs,
    Col::CardIndirectUs,
    Col::CardReflectUs,
    Col::CardTracesUs,
    Col::SpeedCardEffectsUs,
    Col::SpeedCardWaterUs,
    Col::SpeedCardSkyUs,
    Col::CardPostUs,
    Col::SpeedCardHudUs,
    Col::SpeedCardRestUs,
    Col::CardOursUs,
    Col::CardRtBuildUs,
];
const REST: usize = 12;
const OURS: usize = 13;
const RT_BUILD: usize = 14;
/// No part ([`place`]).
const NO_PART: usize = usize::MAX;

/// The pass of a stretch of the title's under the render phase `scope`
/// (`phase N: <name>`; `None`: outside the named phases). Pure.
pub(crate) fn pass_of_phase(scope: Option<&str>) -> usize {
    let Some(scope) = scope else { return REST };
    let name = scope.split_once(": ").map_or("", |(_, n)| n);
    let has = |w: &str| name.contains(w);
    if has("depth prepass") || has("meshlet flush") {
        0
    } else if name.starts_with("g-buffer") {
        1
    } else if has("ray-traced") {
        6
    } else if has("shadows") {
        2
    } else if has("indirect lighting") {
        4
    } else if name == "lighting" {
        3
    } else if has("reflection") {
        5
    } else if has("water") {
        8
    } else if has("post effects") || has("lens distortion") {
        10
    } else if has("hud") || has("phone") || has("radar") || has("front end") {
        11
    } else if has("sky") || has("rain") {
        9
    } else if has("ped damage") || has("trail map") {
        7
    } else {
        REST
    }
}

/// The part ([`card_parts::NAMES`]) of the layer's work named `name`. Pure.
fn our_part(name: &str) -> usize {
    let has = |w: &str| name.contains(w);
    if has("upscal") || has("sharpening") || has("Ray Reconstruction") {
        10
    } else if has("frame generation") {
        11
    } else if has("ray-tracing structure builds") || has("position copies for the builds") {
        12
    } else if has("present") {
        13
    } else if has("copies back behind the lists") {
        14
    } else if has("uploads") || has("readback objects' bytes") {
        17
    } else if has("card copies") || has("mip handles") || has("depth textures") {
        16
    } else {
        19
    }
}

/// The part of the rest a stretch of the title's named `name` under
/// `scope` is in, if any. Pure.
fn rest_part(scope: Option<&str>, name: &str) -> usize {
    if scope.is_some_and(|s| s.ends_with(": trees")) {
        0
    } else if let Some(programs) = name.strip_prefix("draws: ") {
        if programs.contains("mesh ") { 7 } else { 8 }
    } else if name == "draws" {
        8
    } else if name == "dispatches" || name.starts_with("compute ") || name.contains(" compute ") {
        9
    } else {
        NO_PART
    }
}

/// Where a stretch named `name` under `scope` goes: its pass, a second pass
/// it is also in ([`RT_BUILD`] within ours), its part. Pure.
pub(crate) fn place(scope: Option<&str>, name: &str) -> (usize, Option<usize>, usize) {
    if name.starts_with("layer: ") {
        let part = our_part(name);
        (OURS, (part == 12).then_some(RT_BUILD), part)
    } else {
        let pass = pass_of_phase(scope);
        (pass, None, if pass == REST { rest_part(scope, name) } else { NO_PART })
    }
}

/// One queue's ticks by pass and by part (ticks, stretches) since the last
/// report.
#[derive(Clone, Copy)]
pub(crate) struct Ticks {
    passes: [u64; PASSES.len()],
    parts: [[u64; 2]; card_parts::NAMES.len()],
}

impl Default for Ticks {
    fn default() -> Self {
        Ticks { passes: [0; PASSES.len()], parts: [[0; 2]; card_parts::NAMES.len()] }
    }
}

impl Ticks {
    /// A stretch of `ticks` named `name` under `scope`.
    pub(crate) fn add(&mut self, scope: Option<&str>, name: &str, ticks: u64) {
        let (pass, also, part) = place(scope, name);
        self.passes[pass] += ticks;
        if let Some(also) = also {
            self.passes[also] += ticks;
        }
        if let Some(p) = self.parts.get_mut(part) {
            p[0] += ticks;
            p[1] += 1;
        }
    }
}

/// A report window's card time for the black box, µs a frame.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Window {
    pub(crate) frames: u64,
    /// By [`PASSES`].
    pub(crate) passes: [u64; PASSES.len()],
    /// Every timed stretch of both queues.
    pub(crate) timed: u64,
    /// The time between lists (both queues).
    pub(crate) between: u64,
    /// By part: µs, stretches ×10, kinds of work (by name) with time in it.
    pub(crate) parts: Vec<(usize, [u64; 3])>,
}

impl Window {
    /// Adds a queue's `ticks` at `hz` over `frames`, with its timed and
    /// between-lists ticks and the kinds of work by name it summed.
    pub(crate) fn add<'a>(&mut self, t: &Ticks, hz: u64, frames: f64, timed: u64, between: u64, kinds: impl Iterator<Item = &'a str>) {
        let us = |ticks: u64| (ticks as f64 * 1e6 / hz.max(1) as f64 / frames.max(1.0)).round() as u64;
        self.frames = frames as u64;
        for (a, b) in self.passes.iter_mut().zip(t.passes) {
            *a += us(b);
        }
        self.timed += us(timed);
        self.between += us(between);
        let mut named = [0u64; card_parts::NAMES.len()];
        for name in kinds {
            let (_, _, part) = place(None, name);
            if let Some(n) = named.get_mut(part) {
                *n += 1;
            }
        }
        for (i, p) in t.parts.iter().enumerate() {
            if p[0] == 0 {
                continue;
            }
            let x10 = (p[1] as f64 * 10.0 / frames.max(1.0)).round() as u64;
            match self.parts.iter_mut().find(|(j, _)| *j == i) {
                Some((_, v)) => {
                    v[0] += us(p[0]);
                    v[1] += x10;
                    v[2] += named[i];
                }
                None => self.parts.push((i, [us(p[0]), x10, named[i]])),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phases_go_to_their_passes() {
        assert_eq!(PASSES[pass_of_phase(Some("phase 65: g-buffer, depth prepass"))], Col::SpeedCardCullUs);
        assert_eq!(PASSES[pass_of_phase(Some("phase 67: g-buffer, opaque"))], Col::CardGbufferUs);
        assert_eq!(PASSES[pass_of_phase(Some("phase 22: cascade shadows"))], Col::SpeedCardShadowsUs);
        assert_eq!(PASSES[pass_of_phase(Some("phase 47: ray-traced directional shadows"))], Col::CardTracesUs);
        assert_eq!(PASSES[pass_of_phase(Some("phase 1: lighting"))], Col::SpeedCardTiledUs);
        assert_eq!(PASSES[pass_of_phase(Some("phase 19: indirect lighting"))], Col::CardIndirectUs);
        assert_eq!(PASSES[pass_of_phase(Some("phase 43: mirror reflection"))], Col::CardReflectUs);
        assert_eq!(PASSES[pass_of_phase(Some("phase 11: scene, water"))], Col::SpeedCardWaterUs);
        assert_eq!(PASSES[pass_of_phase(Some("phase 15: scene, post effects"))], Col::CardPostUs);
        assert_eq!(PASSES[pass_of_phase(Some("phase 30: hud"))], Col::SpeedCardHudUs);
        assert_eq!(PASSES[pass_of_phase(Some("phase 36: sky and environment prepass"))], Col::SpeedCardSkyUs);
        assert_eq!(PASSES[pass_of_phase(Some("phase 38: ped damage"))], Col::SpeedCardEffectsUs);
        assert_eq!(pass_of_phase(Some("phase 10: scene")), REST);
        assert_eq!(pass_of_phase(Some("phase 99")), REST);
        assert_eq!(pass_of_phase(None), REST);
    }

    #[test]
    fn the_layers_work_is_ours_whatever_the_phase() {
        assert_eq!(place(Some("phase 15: scene, post effects"), "layer: DLSS upscaling"), (OURS, None, 10));
        assert_eq!(place(None, "layer: ray-tracing structure builds"), (OURS, Some(RT_BUILD), 12));
        assert_eq!(place(None, "layer: FSR frame generation").2, 11);
        assert_eq!(place(None, "layer: the present's copy").2, 13);
        assert_eq!(place(None, "layer: texture uploads").2, 17);
        assert_eq!(place(None, "layer: preludes").2, 19);
        assert_eq!(place(Some("phase 9: trees"), "draws: vs a + ps b"), (REST, None, 0));
        assert_eq!(place(None, "draws: mesh a + ps b"), (REST, None, 7));
        assert_eq!(place(None, "compute abc"), (REST, None, 9));
        assert_eq!(place(Some("phase 35: g-buffer"), "draws: vs a + ps b"), (1, None, NO_PART));
    }

    #[test]
    fn a_window_is_microseconds_a_frame() {
        let mut t = Ticks::default();
        t.add(Some("phase 35: g-buffer"), "draws: vs a + ps b", 2_000_000);
        t.add(None, "layer: ray-tracing structure builds", 1_000_000);
        t.add(None, "compute x", 500_000);
        let mut w = Window::default();
        // 1 MHz clock, 100 frames: 2 s of g-buffer is 20 ms a frame.
        w.add(&t, 1_000_000, 100.0, 3_500_000, 100_000, ["compute x", "compute y", "layer: preludes"].into_iter());
        assert_eq!(w.passes[1], 20_000);
        assert_eq!(w.passes[OURS], 10_000);
        assert_eq!(w.passes[RT_BUILD], 10_000);
        assert_eq!(w.passes[REST], 5_000);
        assert_eq!((w.timed, w.between, w.frames), (35_000, 1_000, 100));
        assert_eq!(w.parts, vec![(9, [5_000, 0, 2]), (12, [10_000, 0, 0])]);
    }
}
