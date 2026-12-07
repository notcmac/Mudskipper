//! Probes of the memory system's idle gaps (the performance plan's P0;
//! `MUD_CARD_PROBES`, read at launch; nothing unless set, and nothing a
//! frame shows either way). The recording's BETWEEN line has the card idle
//! some 80 µs before each compare of the card copies ("before our compare
//! after the lists", ~1.0 ms a frame) and as long at each call's start
//! ("before our changed bytes sent up", ~0.7 ms), cause unknown. Each bit
//! moves one suspect where the recording can see it:
//!
//! - `1`: the compare's barrier over all of memory timed on its own, as
//!   [`costs::COMPARE_BARRIER`] on the OURS line, ahead of the compare's
//!   own pair. A gap that moves into it is the barrier's.
//! - `2`: an empty list of ours holding only a pair of timestamps
//!   ([`costs::EMPTY_BEFORE_COMPARE`]) between the game's last list and
//!   the compare; the gap before it is booked before "the empty list
//!   before the compare (probe)" on the BETWEEN line. A gap that moves
//!   there comes with leaving the game's last list (its work finishing,
//!   caches written back); one that stays before the compare comes with
//!   entering the compare's list. The F1 switch `MUD_GAP_PROBE` (live,
//!   off; docs/gpu-plan.md A6) asks for the same list.
//! - `4`: the clock's signal after each call (`Host::card_sent`) on every
//!   other call only: whether the gap at a call's start is that signal.
//!   (The frame line's idle times then end at every other call.)
//!
//! Bits add up (`7`: all three). The two that time need the card's costs
//! measured (F1, or the timed test).

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::Interface;

use super::costs::{self, RingStamp};

const BARRIER_APART: u32 = 1;
const EMPTY_LIST: u32 = 2;
const HALF_SIGNALS: u32 = 4;

/// `MUD_CARD_PROBES` as a number of bits (anything else: none).
fn parse(value: Option<&str>) -> u32 {
    value.and_then(|v| v.trim().parse::<u32>().ok()).map_or(0, |b| b & (BARRIER_APART | EMPTY_LIST | HALF_SIGNALS))
}

fn bits() -> u32 {
    static BITS: OnceLock<u32> = OnceLock::new();
    *BITS.get_or_init(|| {
        let bits = parse(std::env::var("MUD_CARD_PROBES").ok().as_deref());
        if bits != 0 {
            tracing::info!(bits, "probes of the memory system's idle gaps (MUD_CARD_PROBES)");
        }
        bits
    })
}

/// The start of the compare's list: its barrier over all of memory (what
/// the submission's shaders wrote, first), and the compare's own pair of
/// timestamps begun, before the barrier as always or, with bit 1, after it
/// with the barrier timed apart. The barrier's pair and the compare's.
pub(super) fn compare_begin(list: &ID3D12GraphicsCommandList) -> (Option<RingStamp>, Option<RingStamp>) {
    let barrier = if bits() & BARRIER_APART != 0 { costs::ring_begin(list, costs::COMPARE_BARRIER) } else { None };
    let mut compare = if barrier.is_none() { costs::ring_begin(list, costs::COMPARED) } else { None };
    // SAFETY: an open list.
    unsafe {
        list.ResourceBarrier(&[D3D12_RESOURCE_BARRIER {
            Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
            Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
            Anonymous: D3D12_RESOURCE_BARRIER_0 {
                UAV: std::mem::ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER { pResource: std::mem::ManuallyDrop::new(None) }),
            },
        }]);
    }
    if let Some(b) = &barrier {
        costs::ring_end(list, b);
        compare = costs::ring_begin(list, costs::COMPARED);
    }
    (barrier, compare)
}

/// Whether to record [`empty_list`] (bit 2 or `MUD_GAP_PROBE`, the card's
/// costs measured: with measuring off nothing changes).
pub(super) fn empty_wanted() -> bool {
    wanted(bits(), crate::live::GAP_PROBE.get(), costs::on())
}

fn wanted(bits: u32, gap_probe: bool, measured: bool) -> bool {
    (bits & EMPTY_LIST != 0 || gap_probe) && measured
}

/// `prelude` (a free list of the compare's) recorded as an empty list of
/// one pair of timestamps, to go just before the compare: the list and its
/// pair. None if it could not be recorded.
pub(super) fn empty_list(prelude: &super::Prelude) -> Option<(ID3D12CommandList, RingStamp)> {
    let (allocator, list) = prelude;
    // SAFETY: the list's last run finished (the pool gives back only lists
    // whose submission was waited for).
    unsafe {
        allocator.Reset().ok()?;
        list.Reset(allocator, None).ok()?;
        let pair = costs::ring_begin(list, costs::EMPTY_BEFORE_COMPARE);
        if let Some(p) = &pair {
            costs::ring_end(list, p);
        }
        list.Close().ok()?;
        Some((list.cast().ok()?, pair?))
    }
}

/// Whether this call's clock signal goes to the queue: always, or with bit
/// 4 every other call.
pub(super) fn signal_now() -> bool {
    static SKIP_NEXT: AtomicBool = AtomicBool::new(false);
    bits() & HALF_SIGNALS == 0 || !SKIP_NEXT.fetch_xor(true, Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_probes_are_off_unless_asked() {
        assert_eq!(parse(None), 0);
        assert_eq!(parse(Some("")), 0);
        assert_eq!(parse(Some("on")), 0);
        assert_eq!(parse(Some(" 1 ")), BARRIER_APART);
        assert_eq!(parse(Some("6")), EMPTY_LIST | HALF_SIGNALS);
        assert_eq!(parse(Some("15")), 7);
    }

    /// Their pairs count as the compare's, and the empty list's as a kind
    /// of its own, for the time between lists.
    #[test]
    fn the_probes_gaps_are_booked_where_they_tell_apart() {
        assert_ne!(costs::COMPARE_BARRIER, costs::COMPARED);
        assert_ne!(costs::EMPTY_BEFORE_COMPARE, costs::COMPARED);
    }

    /// The empty list: with bit 2 or the F1 switch, and only while the
    /// card is measured.
    #[test]
    fn the_gap_probe_needs_the_card_measured() {
        assert!(!wanted(0, false, true));
        assert!(wanted(EMPTY_LIST, false, true));
        assert!(wanted(0, true, true));
        assert!(!wanted(0, true, false));
        assert!(!wanted(EMPTY_LIST, true, false));
        assert!(!wanted(BARRIER_APART | HALF_SIGNALS, false, true));
    }
}
