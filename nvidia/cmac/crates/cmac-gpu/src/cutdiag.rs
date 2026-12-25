//! `CMAC_CUT_DIAG=1` (off unless set; 2026-12-25, the cut plan's tooling items T5, T8 and T9,
//! `research/cut-plan/sections/00-cross-cutting.md` X12): counters and log lines that the cut
//! plan's Stage 2 decisions read from one diagnostics flight. AMD cards alone (vendor 0x1002): on
//! any other card the switch is off whatever its value, and nothing here runs.
//!
//! Counters and logs only: nothing here changes what the card draws. With the switch off each
//! hook costs one byte load ([`on`]). With it on, the title's render phases are named (as with
//! `CMAC_CARD_TIMES`: `crate::cardzones::phases_named`), a written-down list carries its phase
//! (`crate::cardzones::phased`), and every report (about 5 s, [`report`]) logs one `cut diag`
//! line per part and gives the black box its events (960 and up):
//! - [`reuse`] (G-K4): title memory the phase-78 ray-tracing builds read or write, met by title
//!   work of the phases around them (`cut diag reuse`, `cut_reuse` 960);
//! - the build calls kept apart by their index or position decode, of them those right behind
//!   another call's builds, and of those the ones that would pass the join's other checks and its
//!   range check (G-K8; [`rt_decode`], `cut diag rt join`, `cut_rt_decode` 961);
//! - the title's indirect mesh executions by phase: record counts, count buffers, where their
//!   arguments are, adjacency, pipeline runs and what was sent between them (G-K6 step 1,
//!   [`indirect`], `cut diag indirect mesh`, `cut_indirect` 962);
//! - the depth textures' twins: copies in and out, the DSV binds and clears between, and whether an
//!   in brought back the stencil bytes of the out before (L-K6, PO-M1; [`twins`], `cut diag twin`,
//!   `cut_twin` 963), and once a run the card's `PSSpecifiedStencilRefSupported` (`cut diag caps`,
//!   `cut_caps` 964). The checksums read bytes back ([`readback`]);
//! - the ACES LUT bake's inputs at each dispatch, and whether they are the inputs of the dispatch
//!   before (PO-K3; [`bake`], `cut diag bake`, `cut_bake` 965);
//! - the group counts the card wrote into phase 11's indirect dispatch records and HeatHaze's, read
//!   back, and long card stretches with their program's recent groups (T8, P11-N1; [`groups`],
//!   `cut diag groups` and `cut diag stretch`, `cut_groups` 966 and `cut_stretch` 967);
//! - the draws with a quad sample mask by pixel program: with the variant, whole or hidden, and
//!   by pixels enabled (G-P7-I2; [`quads`], `cut diag quads`, `cut_quads` 968);
//! - the present path each present took (PO-M8; [`present`], `cut diag present`, `cut_present` 969).

pub(crate) mod bake;
pub(crate) mod groups;
pub(crate) mod indirect;
pub(crate) mod present;
pub(crate) mod quads;
pub(crate) mod readback;
pub(crate) mod reuse;
pub(crate) mod twins;

use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering::Relaxed};

/// The switch.
pub(crate) const SWITCH: &str = "CMAC_CUT_DIAG";

/// Whether the diagnostics are on: `CMAC_CUT_DIAG` on an AMD card, one byte once known (1 off, 2
/// on).
#[inline(always)]
pub(crate) fn on() -> bool {
    static STATE: AtomicU8 = AtomicU8::new(0);
    match STATE.load(Relaxed) {
        0 => on_init(&STATE),
        state => state == 2,
    }
}

#[cold]
#[inline(never)]
fn on_init(state: &AtomicU8) -> bool {
    let asked = cmac_core::switch::on(SWITCH);
    let on = parse(asked, asked && crate::hwinfo::amd_card());
    state.store(1 + u8::from(on), Relaxed);
    if on {
        tracing::info!("cut diag: the cut plan's counters are on (CMAC_CUT_DIAG; counters and logs only)");
    } else if asked {
        tracing::info!("cut diag: CMAC_CUT_DIAG is for AMD cards alone; off on this card");
    }
    on
}

/// The switch's value (`asked`) on a card (`amd`): off on any other card's.
fn parse(asked: bool, amd: bool) -> bool {
    asked && amd
}

/// The number of render phase `scope` (`phase N` or `phase N: <name>`, `crate::cardzones::scope`).
pub(crate) fn phase_number(scope: Option<&str>) -> Option<u8> {
    let rest = scope?.strip_prefix("phase ")?;
    let digits = rest.split(|c: char| !c.is_ascii_digit()).next()?;
    digits.parse().ok()
}

/// The render phase the title records on this thread, by number.
pub(crate) fn phase() -> Option<u8> {
    phase_number(crate::cardzones::scope())
}

/// A count of a window ×10 a frame, rounded.
pub(crate) fn x10(n: u64, frames: u64) -> u64 {
    let f = frames.max(1);
    (n * 10 + f / 2) / f
}

/// Four 16-bit fields to a word, highest first (each saturated).
pub(crate) fn pack16(v: [u64; 4]) -> u64 {
    v.iter().fold(0, |w, &x| (w << 16) | x.min(0xFFFF))
}

/// Two 32-bit fields to a word, the first high (each saturated).
pub(crate) fn pack32(hi: u64, lo: u64) -> u64 {
    (hi.min(u64::from(u32::MAX)) << 32) | lo.min(u64::from(u32::MAX))
}

/// Frames presented since the last report.
static FRAMES: AtomicU64 = AtomicU64::new(0);

/// A title present (`crate::host`'s frame meter).
#[inline(always)]
pub(crate) fn frame() {
    if on() {
        FRAMES.fetch_add(1, Relaxed);
    }
}

/// A line of ours: to the log, and to the F2 recording while it records.
pub(crate) fn logged(line: String) {
    crate::overlay::record::logged("CUTDIAG", line);
}

/// Every second from the host's report; every 5 s: each part's line and events.
pub(crate) fn report() {
    if !on() {
        return;
    }
    static LAST: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    {
        let now = std::time::Instant::now();
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        match *last {
            Some(l) if now.duration_since(l) < std::time::Duration::from_secs(5) => return,
            _ => *last = Some(now),
        }
    }
    let frames = FRAMES.swap(0, Relaxed);
    if frames == 0 {
        return;
    }
    let bb = mudskipper_blackbox::running();
    reuse::report(frames, bb);
    rt_decode_report(frames, bb);
    indirect::report(frames, bb);
    twins::report(frames, bb);
    bake::report(frames, bb);
    groups::report(bb);
    quads::report(frames, bb);
    present::report(frames, bb);
    let refused = readback::refused();
    if refused > 0 {
        logged(format!("cut diag read-backs: {refused} not recorded (too many out at once, or no buffer)"));
    }
}

// ---- G-K8: decode-blocked adjacent build calls ----

/// Build calls kept apart by their decode; of them right behind another call's builds with their
/// decode alone in the way; of those, the ones that would pass the join's other checks and range
/// check.
static DECODE: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// A ray-tracing build call that decodes indices or positions (`crate::rt`'s `record_jobs`):
/// `adjacent` where it stands right behind another call's builds with the decode alone in the way,
/// with whether it would pass the join's other checks (`join::own_why`) and its range check
/// (`join::fits`).
pub(crate) fn rt_decode(adjacent: Option<bool>) {
    DECODE[0].fetch_add(1, Relaxed);
    if let Some(fits) = adjacent {
        DECODE[1].fetch_add(1, Relaxed);
        DECODE[2].fetch_add(u64::from(fits), Relaxed);
    }
}

/// The window's line.
fn rt_decode_line(counts: [u64; 3], frames: u64) -> String {
    let f = frames.max(1) as f64;
    format!(
        "cut diag rt join (G-K8, CMAC_CUT_DIAG) over {frames} frames, a frame: {:.2} build calls kept apart by their \
         decode, {:.2} of them right behind another call's builds with the decode alone in the way, {:.2} of those \
         would pass the join's other checks and its range check (the plan builds K8 at 0.5 or more)",
        counts[0] as f64 / f,
        counts[1] as f64 / f,
        counts[2] as f64 / f
    )
}

fn rt_decode_report(frames: u64, bb: bool) {
    let counts = DECODE.each_ref().map(|c| c.swap(0, Relaxed));
    logged(rt_decode_line(counts, frames));
    if bb {
        crate::blackbox::note_cut_rt_decode([x10(counts[0], frames), x10(counts[1], frames), x10(counts[2], frames), frames]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_decode_line_is_a_frame() {
        let l = rt_decode_line([30, 12, 5], 10);
        assert!(l.contains("over 10 frames, a frame: 3.00 build calls"), "{l}");
        assert!(l.contains("1.20 of them right behind"), "{l}");
        assert!(l.contains("0.50 of those would pass"), "{l}");
    }

    #[test]
    fn the_switch_is_off_unless_asked_and_on_amd() {
        assert!(!parse(false, true));
        assert!(!parse(true, false));
        assert!(parse(true, true));
    }

    #[test]
    fn phases_are_read_by_number() {
        assert_eq!(phase_number(Some("phase 78: scene, ray tracing")), Some(78));
        assert_eq!(phase_number(Some("phase 7")), Some(7));
        assert_eq!(phase_number(Some("phase 255: x")), Some(255));
        assert_eq!(phase_number(Some("phase 300: x")), None);
        assert_eq!(phase_number(Some("title records phase 7")), None);
        assert_eq!(phase_number(Some("phase x")), None);
        assert_eq!(phase_number(None), None);
    }

    #[test]
    fn counts_pack() {
        assert_eq!(x10(15, 10), 15);
        assert_eq!(x10(1, 3), 3);
        assert_eq!(x10(5, 0), 50);
        assert_eq!(pack16([1, 2, 3, 0x1_0000]), 0x0001_0002_0003_FFFF);
        assert_eq!(pack32(7, u64::MAX), (7 << 32) | 0xFFFF_FFFF);
    }
}
