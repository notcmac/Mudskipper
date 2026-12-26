//! The AMD speed plan's `translator-tune` lane (`research/speed-plan/exec/lanes.md` section 4, row 14):
//! its black-box codes 721-728 (`mudskipper_blackbox::schema::reserved_events`), recorded through
//! [`super::event`]; its switches through [`super::switch`] or [`super::Switch`], its counters behind
//! [`super::w0::on`].
//!
//! Codes used: 721 `amd_tt_39f0_hoist` (p02-g2, [`hoist_note`]); 722 `amd_tt_wave_count_armed` and
//! 723 `amd_tt_wave_count` (sc-gpu-07's counter, [`wave_count`]). 724-728 are free.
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

/// This lane's rows on the `CMAC_CARD_TIMES` costs line ([`super::card_rows`]): none (p02-g2 is
/// judged per program on 39f0's own row). With the switch on, the line says whether 39f0 was
/// read through the first lane ("no" when armed but never lowered with it).
pub fn card_rows(frames: f64, rows: &mut Vec<super::CardRow>) {
    wave_count::card_rows(frames, rows);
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
}
