//! Lane r-gpu (2026-12-22, ported from larp-more-better v0.8.1): verdicts
//! on four fixes.
//!
//! - `sampler_census` (498), from event 612: console samplers by host
//!   filter and bias, the one-tap anisotropic point ones
//!   (`MUD_SAMPLER_POINT_1X` keeps them point; 0 means the fix is inert in
//!   this run, and that is a finding), the static samplers of filter 0x54;
//!   warns where one-tap ones were made with the switch off.
//! - `d16_bias` (499), from event 613: title pipelines whose depth bias was
//!   scaled x256 for 16-bit depth hosted as 24-bit (`MUD_D16_BIAS`).
//! - `dred_mode` (500), from event 614: device-removed data as the run took
//!   it (now in every build).
//! - `commit_give_back` (501), from events 615 and 616: heaps and buffers
//!   refused for want of memory, made at the one retry after a give-back
//!   or refused again (`MUD_COMMIT_GIVE_BACK`); warns on any refusal.
//! - `r_gpu_state` (502), from event 616: the four switches as the run took
//!   them.

use super::{Severity, Verdict, View};
use crate::payload::{unpack_u16x4, unpack_u32x2};
use crate::schema::{EventKind, EventRec};

/// The cited events' ids: the first eight.
fn cite(v: &mut Verdict, events: &[&EventRec]) {
    if let (Some(first), Some(last)) = (events.first(), events.last()) {
        v.frames = (u64::from(first.frame), u64::from(last.frame));
        v.us = (first.us, last.us);
    }
    v.events = events.iter().take(8).map(|e| e.id).collect();
}

/// A per-mille share as a percent's text.
fn pct(per_mille: u64) -> String {
    format!("{:.1} %", per_mille as f64 / 10.0)
}

fn on_off(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}

/// The device-removed data's mode in words.
fn dred_words(mode: u64) -> &'static str {
    match mode {
        0 => "off",
        1 => "faults (the faulting address only)",
        2 => "light (breadcrumbs and the faulting address, no markers)",
        _ => "full (a marker text for every command)",
    }
}

/// `sampler_census` (498).
pub fn sampler_census(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::SamplerCensus).collect();
    let Some(last) = events.last() else {
        return Vec::new();
    };
    let [console, one_tap] = unpack_u32x2(last.p[0]);
    let [statics, s54] = unpack_u32x2(last.p[1]);
    let [point, linear, aniso, compare] = unpack_u16x4(last.p[2]);
    let [below, above, most, _] = unpack_u16x4(last.p[3]);
    let on = last.aux & 1 != 0;
    let mut v = Verdict::new(
        if one_tap > 0 && !on {
            Severity::Warning
        } else {
            Severity::Info
        },
        format!(
            "Sampler census: {console} console samplers ({one_tap} one-tap anisotropic point, {}), filters point {} / linear {} / \
             anisotropic {} / comparison-min-max {}, bias below 0 {} and above 0 {}, most anisotropy {most}; {statics} static \
             samplers in pipelines made, {s54} of filter 0x54",
            if on {
                "kept point by MUD_SAMPLER_POINT_1X"
            } else {
                "made anisotropic: MUD_SAMPLER_POINT_1X=0"
            },
            pct(point),
            pct(linear),
            pct(aniso),
            pct(compare),
            pct(below),
            pct(above)
        ),
    );
    v.what = "The title's samplers as the host made them. A sampler whose filters are both anisotropic point with an anisotropy \
              of 1 reads one texel on the console; before MUD_SAMPLER_POINT_1X it became anisotropic linear and MUD_ANISO lifted \
              it to 16x, blending texel-exact reads (dither, noise, id or data maps)."
        .into();
    v.cause = if one_tap == 0 {
        "the title made no one-tap anisotropic point sampler in this run: the fix is inert here"
            .into()
    } else if on {
        "one-tap anisotropic point samplers made and kept point".into()
    } else {
        "one-tap anisotropic point samplers made anisotropic (the switch is off)".into()
    };
    if one_tap > 0 {
        v.next.push("window pictures with MUD_SAMPLER_POINT_1X on and =0 at the same spot: patterned surfaces differ where the fix acts".into());
    }
    v.confidence = 0.8;
    cite(&mut v, &events);
    v.key = "texture:sampler_census".into();
    vec![v]
}

/// `d16_bias` (499).
pub fn d16_bias(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::D16Bias).collect();
    let Some(last) = events.last() else {
        return Vec::new();
    };
    let scaled = last.p[0];
    let on = last.aux & 1 != 0;
    let mut v = Verdict::new(
        Severity::Info,
        format!(
            "16-bit depth bias (MUD_D16_BIAS {}): {scaled} title pipelines had their depth bias scaled x256",
            on_off(on)
        ),
    );
    v.what = "The title's 16-bit depth with stencil is hosted as 24-bit depth: a bias step of the title is 256 steps there. A \
              pipeline's bias is scaled once; the known record keeps the title's own."
        .into();
    v.cause = if !on {
        "the switch is off: no bias scaled, none counted".into()
    } else if scaled == 0 {
        "no 16-bit depth pipeline with a bias made in this run: the fix is inert here".into()
    } else {
        "16-bit depth pipelines with a bias made and scaled".into()
    };
    v.confidence = 0.8;
    cite(&mut v, &events);
    v.key = "pipeline:d16_bias".into();
    vec![v]
}

/// `dred_mode` (500).
pub fn dred_mode(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::DredMode).collect();
    let Some(last) = events.last() else {
        return Vec::new();
    };
    let (mode, diagnostics, pipelines) = (last.p[0], last.p[1] != 0, last.p[2] != 0);
    let mut v = Verdict::new(
        Severity::Info,
        format!(
            "Device-removed data: {} in a {} build{}",
            dred_words(mode),
            if diagnostics {
                "diagnostics"
            } else {
                "release"
            },
            if pipelines {
                ", the lists' pipelines named"
            } else {
                ""
            }
        ),
    );
    v.what = "MUD_D3D12_DRED is read in every build now (it was a diagnostics build's only): with light or faults a device loss \
              leaves the stopped list, its command and the faulting address in the log and the device-lost verdict."
        .into();
    v.cause = if mode == 0 {
        "unset: a device loss names no list, command or address".into()
    } else {
        "asked for by MUD_D3D12_DRED".into()
    };
    if mode == 0 {
        v.next.push("to name a device loss: MUD_D3D12_DRED=light (breadcrumbs) or faults (address only, next to free)".into());
    }
    v.confidence = 0.9;
    cite(&mut v, &events);
    v.key = "stability:dred_mode".into();
    vec![v]
}

/// `commit_give_back` (501).
pub fn commit_give_back(view: &View<'_>) -> Vec<Verdict> {
    let refusals: Vec<&EventRec> = view.events_of(EventKind::CommitGiveBack).collect();
    let state: Vec<&EventRec> = view.events_of(EventKind::RGpuState).collect();
    if refusals.is_empty() && state.is_empty() {
        return Vec::new();
    }
    let made = refusals.iter().filter(|e| e.p[2] != 0).count();
    let given_mb: u64 = refusals.iter().map(|e| e.p[1] >> 20).sum();
    let on = state.last().map_or_else(
        || refusals.last().is_some_and(|e| e.p[3] != 0),
        |s| s.p[0] & 4 != 0,
    );
    let refused = refusals.len();
    let mut v = Verdict::new(
        if refused > 0 {
            Severity::Warning
        } else {
            Severity::Info
        },
        format!(
            "Out-of-memory give-back (MUD_COMMIT_GIVE_BACK {}): {refused} heaps or buffers refused for want of memory, {made} made \
             at the one retry after {given_mb} MB given back, {} refused again",
            on_off(on),
            refused - made
        ),
    );
    v.what = "A heap or buffer the system refuses for want of memory gets one give-back pass (the pools' empty and shelved \
              blocks, spare scratch chunks and batch buffers) and one retry, instead of a block left out or the texture pass \
              paused."
        .into();
    v.cause = if refused == 0 {
        "no refusal in this run".into()
    } else if made == refused {
        "the card or the PC ran short of memory; every refusal was made at the retry".into()
    } else {
        "the card or the PC ran short of memory beyond what the pass could give back".into()
    };
    if refused > made {
        v.next.push("look at the memory line and the card's budget at those times (vram_tiers, budget samples)".into());
    }
    v.confidence = 0.8;
    let cited: Vec<&EventRec> = if refusals.is_empty() { state } else { refusals };
    cite(&mut v, &cited);
    v.key = "memory:commit_give_back".into();
    vec![v]
}

/// `r_gpu_state` (502).
pub fn r_gpu_state(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::RGpuState).collect();
    let Some(last) = events.last() else {
        return Vec::new();
    };
    let bits = last.p[0];
    let mut v = Verdict::new(
        Severity::Info,
        format!(
            "Lane r-gpu fixes in place: one-tap point samplers {} (MUD_SAMPLER_POINT_1X), 16-bit depth bias {} (MUD_D16_BIAS), \
             out-of-memory give-back {} (MUD_COMMIT_GIVE_BACK), device-removed data {}",
            on_off(bits & 1 != 0),
            on_off(bits & 2 != 0),
            on_off(bits & 4 != 0),
            dred_words(last.p[1])
        ),
    );
    v.what = "Four ports from larp-more-better v0.8.1: the samplers' one-tap point rule, the 16-bit depth bias scale, the \
              out-of-memory give-back and device-removed data in every build."
        .into();
    v.cause = "the switches as the run took them".into();
    v.confidence = 1.0;
    cite(&mut v, &events);
    v.key = "stability:r_gpu_state".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;
    use crate::payload::{pack_u16x4, pack_u32x2};

    fn ev(id: u64, kind: EventKind, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec {
            id,
            us: id * 1_000_000,
            frame: (id * 60) as u32,
            kind: kind as u16,
            aux,
            p,
            ..Default::default()
        }
    }

    fn view<'a>(e: &'a [EventRec]) -> View<'a> {
        View {
            frames: &[],
            events: e,
            history: &[],
            source: Source::None,
            online: false,
        }
    }

    #[test]
    fn nothing_without_events() {
        for run in [
            sampler_census,
            d16_bias,
            dred_mode,
            commit_give_back,
            r_gpu_state,
        ] {
            assert!(run(&view(&[])).is_empty());
        }
    }

    #[test]
    fn the_census_is_told_and_one_tap_samplers_with_the_switch_off_warn() {
        let p = [
            pack_u32x2(1000, 0),
            pack_u32x2(5000, 12),
            pack_u16x4(100, 400, 450, 50),
            pack_u16x4(200, 10, 16, 0),
        ];
        let v = sampler_census(&view(&[ev(1, EventKind::SamplerCensus, 1, p)]));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(
            v[0].title.contains("1000 console samplers (0 one-tap")
                && v[0].title.contains("12 of filter 0x54"),
            "{}",
            v[0].title
        );
        assert!(v[0].title.contains("anisotropic 45.0 %"), "{}", v[0].title);
        assert!(v[0].cause.contains("inert"), "{}", v[0].cause);
        let p = [pack_u32x2(1000, 3), 0, 0, 0];
        let v = sampler_census(&view(&[ev(1, EventKind::SamplerCensus, 0, p)]));
        assert_eq!(v[0].severity, Severity::Warning);
        let v = sampler_census(&view(&[ev(1, EventKind::SamplerCensus, 1, p)]));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].cause.contains("kept point"), "{}", v[0].cause);
    }

    #[test]
    fn the_d16_bias_count_is_told() {
        let v = d16_bias(&view(&[ev(1, EventKind::D16Bias, 1, [0, 0, 0, 0])]));
        assert!(
            v[0].title.contains("MUD_D16_BIAS on): 0 title pipelines"),
            "{}",
            v[0].title
        );
        assert!(v[0].cause.contains("inert"));
        let v = d16_bias(&view(&[
            ev(1, EventKind::D16Bias, 1, [0, 0, 0, 0]),
            ev(2, EventKind::D16Bias, 1, [4, 4, 0, 0]),
        ]));
        assert!(v[0].title.contains(": 4 title pipelines"), "{}", v[0].title);
    }

    #[test]
    fn the_dred_mode_is_told() {
        let v = dred_mode(&view(&[ev(1, EventKind::DredMode, 0, [0, 0, 0, 0])]));
        assert!(
            v[0].title.contains("off in a release build"),
            "{}",
            v[0].title
        );
        assert_eq!(v[0].next.len(), 1);
        let v = dred_mode(&view(&[ev(1, EventKind::DredMode, 2, [2, 0, 1, 0])]));
        assert!(
            v[0].title.contains("light") && v[0].title.contains("pipelines named"),
            "{}",
            v[0].title
        );
    }

    #[test]
    fn refusals_warn_and_none_is_told() {
        let state = ev(1, EventKind::RGpuState, 0, [7, 0, 0, 0]);
        let v = commit_give_back(&view(std::slice::from_ref(&state)));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(
            v[0].title.contains("MUD_COMMIT_GIVE_BACK on): 0 heaps"),
            "{}",
            v[0].title
        );
        let events = [
            state,
            ev(
                2,
                EventKind::CommitGiveBack,
                1,
                [256 << 20, 512 << 20, 1, 1],
            ),
            ev(3, EventKind::CommitGiveBack, 3, [64 << 20, 0, 0, 1]),
        ];
        let v = commit_give_back(&view(&events));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(
            v[0].title.contains("2 heaps or buffers refused")
                && v[0].title.contains("1 made")
                && v[0].title.contains("512 MB"),
            "{}",
            v[0].title
        );
        assert!(v[0].title.contains("1 refused again"), "{}", v[0].title);
    }

    #[test]
    fn the_state_is_told() {
        let v = r_gpu_state(&view(&[ev(1, EventKind::RGpuState, 0, [5, 1, 0, 0])]));
        assert!(
            v[0].title.contains("samplers on")
                && v[0].title.contains("bias off")
                && v[0].title.contains("give-back on"),
            "{}",
            v[0].title
        );
        assert!(v[0].title.contains("faults"), "{}", v[0].title);
    }
}
