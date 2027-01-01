//! Mud-Vision's black-box event codes: the reserved range 1002-1023 (`reserved_events::MUDVISION`
//! in the black box's schema), and the helpers they are emitted through.

/// The reserved range.
pub(crate) const RANGE: std::ops::Range<u16> = 1002..1024;

/// aux OffReason; p mode bits, slides_each, vram_mb, frames.
pub(crate) const STATE: u16 = 1002;
/// aux mark 0-7; p p5/p50/p95/p99 µs.
pub(crate) const STAMPS: u16 = 1003;
/// aux queue (1 present, 2 compute); p start_p50_us, start_p99_us, run_us, frames.
pub(crate) const PROBE: u16 = 1004;
/// p lead_p5_us (+2^31), lead_p50_us (+2^31), negative_frames, frames.
pub(crate) const CAMERA_AHEAD: u16 = 1005;
/// p shown, dropped_early, added_late, skipped_gate.
pub(crate) const SLIDES: u16 = 1006;
/// aux queue; p wait_us_p99, slide_card_us_p50, slide_card_us_p99, frames.
pub(crate) const QUEUE: u16 = 1007;
/// aux 0: p motion_matches_fsr, depth_matches_fsr, cut_at_phase, frames; aux 1 (the copy's skips, `inputs`): p again,
/// sizes_refused, surfaces_dropped, remake_wait; aux 2 (STEADY's GLASS, `inputs`): N's own depth for N's slides, p
/// used, not_held, not_done, size_or_all_held.
pub(crate) const TARGET: u16 = 1008;
/// p present_us_p99, blocked, buffers, latency_set.
pub(crate) const PRESENT: u16 = 1009;
/// p step_err_p99_us, content_err_p99_us, hold_max_us, frames (on the card grid the first two are aux 1's). aux 1
/// (`cardgrid`, either grid): every picture of ours on the card's timeline, where it flips: p card_step_err_p99_us,
/// card_content_err_p99_us, card_step_p95_us, card_step_p50_us.
pub(crate) const SPACING: u16 = 1010;
/// aux source; p step_us_p50, step_us_p99, zero_steps, frames.
pub(crate) const SIMSTEP: u16 = 1011;
/// p maps_found, read_in_place, mask_in_time, frames.
pub(crate) const SHADOW: u16 = 1012;
/// p layer_found, used, frames, 0.
pub(crate) const REFLECT: u16 = 1013;
/// p revealed_px_permille, filled_permille, frames, 0.
pub(crate) const FILL: u16 = 1014;
/// aux slides with no tie for their N+1 (u16); p turns, capped, snapback_px_p99, frames.
pub(crate) const INPUTCAM: u16 = 1015;
/// p pack_u16x4(cut, jump, no_velocity, paused), pack_u16x4(fast_real, remaking, unfocused, memory), no_picture, frames.
/// aux 1 the card's cut line (`present`); aux 2 the stall line (`present::GATES_STALL`, 2026-12-31): p reason code,
/// ms with no slide, frames blocked, 1 when slides came again; the note names the reason.
pub(crate) const GATES: u16 = 1016;
/// aux variant; p marks, refused, frames_on, frames.
pub(crate) const ANTILAG: u16 = 1017;
/// aux level; p bytes_made, free_room_mb, budget_mb, card_gb.
pub(crate) const MEMORY: u16 = 1018;
/// p frac_timeouts (with the card grid's gates let go by their hold, `cardgrid::hold_most`), waitable_timeouts,
/// idle_drains_over_1s, lists_unsent.
pub(crate) const GUARD: u16 = 1019;
/// p frames_written, bytes, 0, 0. aux 1 (the slide recorder, `slidecap`, at F2's stop): p copies out, read, held
/// until their own fence, recorded not yet presented; aux 2 (later): p the copies held at the stop, let go after
/// their fences.
pub(crate) const CAPTURE: u16 = 1020;
/// Slide 1 (`present`): p made_camera, made_gap, fell_back, not_made (also slides with N+1's motion not made).
pub(crate) const SLIDE1: u16 = 1021;
/// The pacer (`present`; aux 1 in FRAC=fence, aux 2 on the card grid): p kept_held, anchor_moved, anchor_gave_up,
/// frac_slides (card grid: the slides sent behind a gate).
pub(crate) const PACE: u16 = 1022;
/// N's own picture against the card (`present`): p card_lag_p50_us, card_lag_p95_us (its list seen run after its
/// Present call, measured to the end even past N+1), pending_at_next (not run when N+1 came), warming (frames
/// planned with no slide while the slide passes were built off the pacer).
pub(crate) const ANCHOR: u16 = 1023;

/// A Mud-Vision event (`crate::amd_speed::event`); nothing when the black box is not running.
pub(crate) fn emit(code: u16, aux: u16, p: [u64; 4]) {
    debug_assert!(RANGE.contains(&code), "{code}: not a Mud-Vision code");
    let _ = crate::amd_speed::event(code, aux, p);
}

/// [`emit`] with a free-text note (`crate::amd_speed::event_note`).
pub(crate) fn emit_note(code: u16, aux: u16, p: [u64; 4], note: &str) {
    debug_assert!(RANGE.contains(&code), "{code}: not a Mud-Vision code");
    let _ = crate::amd_speed::event_note(code, aux, p, note);
}

/// p5/p50/p95/p99 of a window's samples (µs), for every "_p.." field: nearest rank on the sorted samples
/// (`samples` is sorted in place). All 0 for an empty window.
pub(crate) fn percentiles(samples: &mut [u32]) -> [u32; 4] {
    if samples.is_empty() {
        return [0; 4];
    }
    samples.sort_unstable();
    let n = samples.len();
    // Nearest rank: the ceil(q·n)-th smallest (1-based), q in hundredths.
    let at = |q: usize| samples[((q * n).div_ceil(100)).clamp(1, n) - 1];
    [at(5), at(50), at(95), at(99)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentiles_empty_is_zero() {
        assert_eq!(percentiles(&mut []), [0; 4]);
    }

    #[test]
    fn percentiles_one_sample() {
        assert_eq!(percentiles(&mut [7]), [7; 4]);
    }

    #[test]
    fn percentiles_nearest_rank_of_one_to_hundred() {
        let mut s: Vec<u32> = (1..=100).rev().collect();
        assert_eq!(percentiles(&mut s), [5, 50, 95, 99]);
        assert!(s.windows(2).all(|w| w[0] <= w[1]), "sorted in place");
    }

    #[test]
    fn percentiles_small_window() {
        // n = 10: ranks ceil(0.5)=1, 5, ceil(9.5)=10, ceil(9.9)=10.
        let mut s = [90, 10, 50, 30, 70, 20, 40, 60, 80, 100];
        assert_eq!(percentiles(&mut s), [10, 50, 100, 100]);
    }

    #[test]
    fn codes_in_range() {
        for c in [STATE, STAMPS, PROBE, CAMERA_AHEAD, SLIDES, QUEUE, TARGET, PRESENT, SPACING, SIMSTEP, SHADOW, REFLECT,
            FILL, INPUTCAM, GATES, ANTILAG, MEMORY, GUARD, CAPTURE, SLIDE1, PACE, ANCHOR]
        {
            assert!(RANGE.contains(&c));
        }
    }
}
