//! sc-barriers-06 (F0051; speed plan section 3, 2026-12-26): reuse the title thread's small
//! scratch in `list::thin` on AMD by one switch, `CMAC_AMD_THIN_REUSE`.
//!
//! Two allocations the title thread makes while it writes a recording down:
//! - At each chunk's hand-over the front's pins (`Front::refs`, the COM objects its words name)
//!   move into the recording. Without `CMAC_REV5=recording` the vector is taken whole, so the
//!   next bind that pins allocates it again. With the switch on it is appended (copied) and the
//!   front keeps its empty storage when that is at most `KEEP_REFS` (256 pointers, 2 KiB), as the
//!   `recording` experiment already does; a front between recordings keeps it too.
//! - A barrier call of at most four groups is written and read back through arrays on the stack
//!   (`write_groups` / `with_groups`), as `CMAC_REV5=packets` already does, instead of three or
//!   four small heap vectors per call.
//!
//! Neither changes the words written: the stack packet is byte-equal to the heap one
//! (`inline_barrier_packets_match_the_reference_stream_and_records`), and the pins keep their
//! order and are released at the same time. So the commands the card gets and the picture are
//! the same with the switch on or off.
//!
//! On only with the switch set on an AMD card (vendor 0x1002, [`super::super::Switch`]). Off,
//! and on every other card, the paths are as before. The counts are kept only with
//! [`w0::on`] (`CMAC_AMD_W0_COUNTERS` on an AMD card), switch or not, so an off flight gives the
//! regrow baseline. Each window (`host::carrying::line`): black-box event 856 `amd.thin_reuse`
//! ([`payload`]) and the log line "thin reuse: chunks C, inline barrier packets P, pin regrows
//! R a frame ..." ([`text`]).

use super::super::w0::{self, Counter};

/// The switch.
pub const SWITCH: &str = "CMAC_AMD_THIN_REUSE";

/// The lane's black-box code for the window (`amd.thin_reuse`).
pub const CODE: u16 = 856;

static THIN_REUSE: super::super::Switch = super::super::Switch::new(SWITCH);

/// Whether the switch is on (set, and an AMD card). One atomic load once the host device is made;
/// two while it is unset.
#[inline]
pub fn on() -> bool {
    THIN_REUSE.on()
}

/// Chunks whose pins were appended by the switch, the front keeping its storage.
static CHUNKS: Counter = Counter::new();
/// Barrier calls of at most four groups written on the stack (switch or `CMAC_REV5=packets`).
static PACKETS: Counter = Counter::new();
/// Pins that had to grow the front's vector (an allocation on the title thread).
static REGROWS: Counter = Counter::new();

/// A chunk's pins appended, the front's storage kept.
#[inline]
pub fn chunk_kept() {
    CHUNKS.add(1);
}

/// A barrier call written as a stack packet.
#[inline]
pub fn packet() {
    PACKETS.add(1);
}

/// A pin about to grow the front's vector.
#[inline]
pub fn regrow() {
    REGROWS.add(1);
}

/// Event 856's words: p0 chunks, p1 inline barrier packets, p2 pin regrows, each ×10 a frame;
/// p3 the switch (1 on, 0 off). `aux`: the window's frames.
pub fn payload(counts: [u64; 3], frames: f64, on: bool) -> [u64; 4] {
    let frames = frames.max(1.0);
    let x10 = |n: u64| (n as f64 / frames * 10.0).round() as u64;
    [x10(counts[0]), x10(counts[1]), x10(counts[2]), u64::from(on)]
}

/// The window's log line.
pub fn text(counts: [u64; 3], frames: f64, on: bool) -> String {
    let frames = frames.max(1.0);
    let a = |n: u64| n as f64 / frames;
    format!(
        "thin reuse: chunks {:.1}, inline barrier packets {:.1}, pin regrows {:.1} a frame; {SWITCH} {} \
         (sc-barriers-06, CMAC_AMD_W0_COUNTERS)",
        a(counts[0]),
        a(counts[1]),
        a(counts[2]),
        if on { "on" } else { "off" },
    )
}

/// `host::carrying::line`, each window: the event and the line, then the counts start again.
/// Nothing at all unless [`w0::on`], or when nothing was counted.
pub fn window(frames: f64) {
    if !w0::on() {
        return;
    }
    let counts = [CHUNKS.take(), PACKETS.take(), REGROWS.take()];
    if counts.iter().all(|&n| n == 0) {
        return;
    }
    let on = on();
    let aux = frames.max(1.0).min(f64::from(mudskipper_blackbox::AUX_FRAMES)) as u16;
    super::super::event(CODE, aux, payload(counts, frames, on));
    tracing::info!("{}", text(counts, frames, on));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// NVIDIA (any card but 0x1002): off whatever is set.
    #[test]
    fn off_on_other_cards() {
        crate::amd_speed::test_card(false, || {
            assert!(!on());
            assert!(!w0::on());
        });
        assert!(!crate::amd_speed::on_for(true, false));
    }

    #[test]
    fn the_window_reads_a_frame() {
        let p = payload([600, 1200, 30], 300.0, true);
        assert_eq!(p, [20, 40, 1, 1]);
        assert_eq!(payload([0, 0, 0], 0.0, false), [0, 0, 0, 0]);
        let line = text([600, 1200, 30], 300.0, false);
        assert!(line.starts_with("thin reuse: chunks 2.0, inline barrier packets 4.0, pin regrows 0.1 a frame"), "{line}");
        assert!(line.contains("CMAC_AMD_THIN_REUSE off"), "{line}");
    }
}
