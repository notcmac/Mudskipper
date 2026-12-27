//! The AMD speed plan's `translator-tune` lane (`research/speed-plan/exec/lanes.md` section 4, row 14):
//! its black-box codes 721-728 (`mudskipper_blackbox::schema::reserved_events`), recorded through
//! [`super::event`]; its switches through [`super::switch`] or [`super::Switch`], its counters behind
//! [`super::w0::on`].
//!
//! Codes used: 721 `amd_tt_39f0_hoist` (p02-g2, [`hoist_note`]); 722 `amd_tt_wave_count_armed` and
//! 723 `amd_tt_wave_count` (sc-gpu-07's counter, [`wave_count`]); 724 `amd_tt_half_fma` (p05-a5,
//! [`half_fma_note`]). 725-728 are free.
//!
//! p02-g2 (`CMAC_AMD_39F0_HOIST_BOUND`, `cmac_shader::emit::amd_speed::translator_tune`): the
//! translator reads 39f0's loop bound through the first lane on an AMD host; it tells this module
//! when the program is keyed with the switch on and each time a lowering does it. Logged as
//! "39f0 loop bound: ...", recorded as event 721, meta `amd.39f0_hoist`. Whether the driver then
//! keeps the bound in a register, and the scratch loads left in the loop, are RGA's to say (Stage C
//! pre-flight): the run can only say what the translator made.

use cmac_shader::emit::amd_speed::translator_tune as tt;

/// sc-gpu-07's counter (`CMAC_AMD_WAVE_SKIP_COUNT`): a53a's whole-wave `m == 0` at its big
/// legacy-product selects.
pub mod wave_count;

/// Event 721: the 39f0 loop bound form. `aux` = [`tt::HoistKind::code`] (0 armed, 1 read through
/// the first lane); words: program hash, bounds read through the first lane so far, the site's
/// byte offset, the site's dword.
pub const EVENT_39F0_HOIST: u16 = 721;

/// The host is made (`host.rs`, beside the other translator notes): on an AMD card with
/// `CMAC_AMD_39F0_HOIST_BOUND` set, the translator's note is registered and the switch said.
/// Nothing on another card or with the switch unset (no log line, no meta, no event).
pub fn start(is_amd: bool) {
    wave_count::start(is_amd);
    half_fma_start(is_amd);
    overhaul_start(is_amd);
    if !start_plan(is_amd, crate::amd_speed::switch(tt::HOIST_BOUND)) {
        return;
    }
    tt::set_note(hoist_note);
    tracing::info!(switch = tt::HOIST_BOUND, "39f0 loop bound: armed (read through the first lane at {:#x} dword {}), in register: RGA", tt::BOUND_AT, tt::BOUND_DWORD);
    mudskipper_blackbox::set_meta("amd.39f0_hoist", "armed, not yet lowered");
}

/// Whether [`start`] registers anything: an AMD card and the switch on. Pure.
pub const fn start_plan(is_amd: bool, on: bool) -> bool {
    is_amd && on
}

/// The log line's words for a note.
pub fn hoist_text(n: &tt::HoistNote) -> String {
    match n.kind {
        tt::HoistKind::Armed => format!(
            "39f0 loop bound: program {:016x} keyed with the switch on, first-lane read due at {:#x} dword {}",
            n.program, n.at, n.dword
        ),
        tt::HoistKind::Wrapped => format!(
            "39f0 loop bound: in register yes (first-lane read at {:#x} dword {}, lowerings {}), scratch loads in loop: RGA",
            n.at, n.dword, n.wraps
        ),
    }
}

/// The translator's note (`tt::set_note`): a log line, event 721 and the meta.
fn hoist_note(n: &tt::HoistNote) {
    let text = hoist_text(n);
    tracing::info!(program = format!("{:016x}", n.program), wraps = n.wraps, "{text}");
    if mudskipper_blackbox::running() {
        super::event(EVENT_39F0_HOIST, n.kind.code(), [n.program, n.wraps, n.at as u64, u64::from(n.dword)]);
        let meta = match n.kind {
            tt::HoistKind::Armed => "armed, not yet lowered".to_owned(),
            tt::HoistKind::Wrapped => format!("read through the first lane, lowerings {}", n.wraps),
        };
        mudskipper_blackbox::set_meta("amd.39f0_hoist", &meta);
    }
}

/// Event 724: p05-a5's native half fma in 59b1 (`CMAC_AMD_HALF_ALU_FMA`). `aux` =
/// [`hf::FmaKind::code`] (0 armed: keyed with the switch on, once; 1 a lowering surveyed); words:
/// program hash, native `v_fma_f16` | `v_fmac_f16` << 32, native `v_pk_fma_f16` | kept << 32,
/// lowerings so far.
pub const EVENT_HALF_FMA: u16 = 724;

use cmac_shader::emit::amd_speed::translator_tune::half_fma as hf;

/// p05-a5 at the host's start: on an AMD card with the switch set, the translator's note is
/// registered and the switch said. Nothing on another card or with the switch unset.
fn half_fma_start(is_amd: bool) {
    if !start_plan(is_amd, crate::amd_speed::switch(hf::SWITCH)) {
        return;
    }
    hf::set_note(half_fma_note);
    tracing::info!(switch = hf::SWITCH, "half fma: armed for 59b1 (native v_fma_f16, rounded once as the console; not today's bits: a user picture call before any default)");
    mudskipper_blackbox::set_meta("amd.half_alu_fma", "armed, not yet lowered");
}

/// The log line's words for a note.
pub fn half_fma_text(n: &hf::FmaNote) -> String {
    match n.kind {
        hf::FmaKind::Armed => format!("half fma: program {:016x} keyed with the switch on, native v_fma_f16 due", n.program),
        hf::FmaKind::Lowered => format!(
            "half fma: program {:016x} native v_fma_f16 sites {} ({}), kept {} ({}), lowerings {}",
            n.program,
            n.sites.native_total(),
            n.sites.native_text(),
            n.sites.kept_total(),
            n.sites.kept_text(),
            n.counts.lowerings
        ),
    }
}

/// Event 724's words for a note.
pub fn half_fma_words(n: &hf::FmaNote) -> [u64; 4] {
    let s = &n.sites;
    [
        n.program,
        u64::from(s.native[0]) | u64::from(s.native[1]) << 32,
        u64::from(s.native[2]) | u64::from(s.kept_total()) << 32,
        n.counts.lowerings,
    ]
}

/// The translator's note (`hf::set_note`): a log line, event 724 and the meta.
fn half_fma_note(n: &hf::FmaNote) {
    let text = half_fma_text(n);
    tracing::info!(program = format!("{:016x}", n.program), "{text}");
    if mudskipper_blackbox::running() {
        super::event(EVENT_HALF_FMA, n.kind.code(), half_fma_words(n));
        let meta = match n.kind {
            hf::FmaKind::Armed => "armed, not yet lowered".to_owned(),
            hf::FmaKind::Lowered => format!("native {}, kept {}, lowerings {}", n.counts.native, n.counts.kept, n.counts.lowerings),
        };
        mudskipper_blackbox::set_meta("amd.half_alu_fma", &meta);
    }
}

use cmac_shader::emit::amd_speed::overhaul as oh;

/// The next plan's scale-2 and risk-1 at the host's start (2026-12-27): on an AMD card, one log
/// line and the meta `amd.overhaul` say the generation gate and the overhaul's armed list, and the
/// translator's note is registered (a line per armed program keyed). No event code of its own in
/// this round. Nothing on another card (the NVIDIA log is as it was).
fn overhaul_start(is_amd: bool) {
    if !is_amd {
        return;
    }
    oh::set_note(overhaul_note);
    let rdna3 = cmac_shader::emit::amd_speed::host_rdna3();
    let (_, unread) = oh::setting();
    let text = overhaul_start_text(&oh::armed_now(), rdna3, unread);
    tracing::info!(switch = oh::SWITCH, rdna3, "{text}");
    mudskipper_blackbox::set_meta("amd.overhaul", &text);
}

/// The start line's words (pure): the generation gate, the armed programs and the words of the
/// switch that were not read.
pub fn overhaul_start_text(armed: &[u64], rdna3: bool, unread: &[String]) -> String {
    let gate = if rdna3 { "RDNA 3: area-2 defaults may go on" } else { "not RDNA 3: area-2 defaults stay stock" };
    let list = if armed.is_empty() {
        "none".to_owned()
    } else {
        armed.iter().map(|h| format!("{h:016x}")).collect::<Vec<_>>().join(", ")
    };
    let mut text = format!("translator overhaul: {gate}; armed {} ({list})", armed.len());
    if !unread.is_empty() {
        text.push_str(&format!("; unread words in {}: {}", oh::SWITCH, unread.join(" ")));
    }
    text
}

/// The note's words (pure).
pub fn overhaul_text(n: &oh::OverhaulNote) -> String {
    format!(
        "translator overhaul: program {:016x} keyed with its own overhaul key, transforms {}, keys made so far {}",
        n.program, n.transforms, n.keyed
    )
}

/// The translator's note (`oh::set_note`): a log line and the meta.
fn overhaul_note(n: &oh::OverhaulNote) {
    let text = overhaul_text(n);
    tracing::info!(program = format!("{:016x}", n.program), "{text}");
    mudskipper_blackbox::set_meta("amd.overhaul_keyed", &text);
}

/// This lane's rows on the `CMAC_CARD_TIMES` costs line ([`super::card_rows`]): none (p02-g2 is
/// judged per program on 39f0's own row). With the switch on, the line says whether 39f0 was
/// read through the first lane ("no" when armed but never lowered with it).
pub fn card_rows(frames: f64, rows: &mut Vec<super::CardRow>) {
    wave_count::card_rows(frames, rows);
    static FMA_SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let f = hf::counts();
    if f.armed && !FMA_SAID.swap(true, std::sync::atomic::Ordering::Relaxed) {
        tracing::info!("half fma: programs {}, native v_fma_f16 sites {}, kept {}, lowerings {} (59b1's own row judges it)", f.programs, f.native, f.kept, f.lowerings);
    }
    static SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let c = tt::counts();
    if c.armed && !SAID.swap(true, std::sync::atomic::Ordering::Relaxed) {
        let yes = if c.wraps > 0 { "yes" } else { "no" };
        tracing::info!("39f0 loop bound: in register {yes} (first-lane reads {}), scratch loads in loop: RGA", c.wraps);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_starts_off_amd_or_with_the_switch_off() {
        assert!(!start_plan(false, false));
        assert!(!start_plan(false, true), "NVIDIA: nothing registered");
        assert!(!start_plan(true, false));
        assert!(start_plan(true, true));
        // The switch itself: off on another card whatever is set.
        assert!(!crate::amd_speed::on_for(true, false));
        crate::amd_speed::test_card(false, || assert!(!crate::amd_speed::switch(tt::HOIST_BOUND)));
    }

    #[test]
    fn the_code_is_the_lanes_and_the_line_says_yes() {
        assert!(crate::amd_speed::plan_code(EVENT_39F0_HOIST));
        assert_eq!(mudskipper_blackbox::schema::reserved_events::speed_plan_lane(EVENT_39F0_HOIST), mudskipper_blackbox::schema::reserved_events::speed_plan_lane(728));
        let n = tt::HoistNote { program: tt::BOUND_PROGRAM, kind: tt::HoistKind::Wrapped, wraps: 2, at: 0x978, dword: 1 };
        assert!(hoist_text(&n).starts_with("39f0 loop bound: in register yes"));
        let a = tt::HoistNote { kind: tt::HoistKind::Armed, ..n };
        assert!(hoist_text(&a).contains("39f0e9aeb156a61c"));
        assert_eq!((tt::HoistKind::Armed.code(), tt::HoistKind::Wrapped.code()), (0, 1));
    }

    /// scale-2 / risk-1: the start line's facts by typed parts (no log is read).
    #[test]
    fn the_overhaul_start_line_names_the_gate_and_the_armed_programs() {
        let none = overhaul_start_text(&[], false, &[]);
        assert!(none.contains("not RDNA 3") && none.contains("armed 0 (none)"));
        let two = overhaul_start_text(&[0x39f0_e9ae_b156_a61c, 1], true, &["nope".to_owned()]);
        assert!(two.contains("RDNA 3: area-2") && two.contains("armed 2 (39f0e9aeb156a61c, 0000000000000001)"));
        assert!(two.contains("nope"));
        let n = oh::OverhaulNote { program: 0x39f0_e9ae_b156_a61c, transforms: 0, keyed: 3 };
        assert!(overhaul_text(&n).contains("39f0e9aeb156a61c"));
        // The default list: nothing armed today on any card.
        assert!(oh::DEFAULT_ARMED.is_empty());
    }

    #[test]
    fn half_fma_is_off_on_nvidia_and_its_event_is_the_lanes() {
        // NVIDIA / another card: the switch is off whatever is set, so nothing is registered.
        crate::amd_speed::test_card(false, || assert!(!crate::amd_speed::switch(hf::SWITCH)));
        assert!(!start_plan(false, true));
        assert!(crate::amd_speed::plan_code(EVENT_HALF_FMA));
        assert_eq!(mudskipper_blackbox::schema::reserved_events::speed_plan_lane(EVENT_HALF_FMA), mudskipper_blackbox::schema::reserved_events::speed_plan_lane(721));
        let sites = hf::FmaSites { native: [30, 6, 20], kept: [1, 0, 2, 0] };
        let counts = hf::FmaCounts { armed: true, programs: 1, native: 56, kept: 3, lowerings: 2 };
        let n = hf::FmaNote { program: hf::PROGRAMS[0], kind: hf::FmaKind::Lowered, sites, counts };
        assert_eq!(
            half_fma_text(&n),
            "half fma: program 59b1ba494f18c894 native v_fma_f16 sites 56 (v_fma_f16 30, v_fmac_f16 6, v_pk_fma_f16 20), kept 3 (rtz 1, omod 2), lowerings 2"
        );
        assert_eq!(half_fma_words(&n), [hf::PROGRAMS[0], 30 | 6 << 32, 20 | 3 << 32, 2]);
        assert_eq!((hf::FmaKind::Armed.code(), hf::FmaKind::Lowered.code()), (0, 1));
    }
}
