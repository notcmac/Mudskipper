//! sc-gpu-07's counter, the host side (`CMAC_AMD_WAVE_SKIP_COUNT`, an AMD card only, off unless
//! set; the translator side is `cmac_shader::emit::amd_speed::translator_tune::wave_count`).
//!
//! With the switch on, every view heap keeps one more of its first dynamic slots for good
//! ([`fixed_slots`]: the slot after the loop report's, `wave_count::count_slot`) and shows there a
//! small buffer the CPU maps ([`show`]). The translator then adds, in program a53a only, at each
//! of its big legacy-product selects, four counts into that buffer: lanes, lanes with `m == 0`,
//! waves, and waves in which every lane has `m == 0`. [`card_rows`] (the `CMAC_CARD_TIMES` report)
//! reads them and logs "wave skip count: ..." per site, with events 722 and 723.
//!
//! The answer it is for (gate-a2-census-b, sc-gpu-07): the wave-skip port of those cones waits
//! for the share of a53a's waves whose every lane has `m == 0`. A counting run's a53a time is not
//! a53a's time (wave operations and atomics in it): judge time on a run with the switch off.
//!
//! Off, and on any other card: no slot kept, no buffer, no line, no event; the view heaps are
//! made exactly as before and no translation changes (the translator counts only once
//! [`fixed_slots`] has said the slot is kept).

use cmac_shader::emit::amd_speed::translator_tune::wave_count as wc;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use windows::Win32::Graphics::Direct3D12::ID3D12Resource;

/// Event 722: a lowering of a53a that counts. `aux` = sites found (at most 0x7fff); words: the
/// program's hash, lowerings that counted so far, the first two cones' sizes (low 32 bits: the
/// first), the next two.
pub const EVENT_ARMED: u16 = 722;

/// Event 723: a site's counts at a report, since the start. `aux` = the site (0-3); words: waves,
/// waves whose every lane has `m == 0`, lanes, lanes with `m == 0`.
pub const EVENT_COUNTS: u16 = 723;

static COUNT: crate::amd_speed::Switch = crate::amd_speed::Switch::new(wc::WAVE_COUNT);

/// The first dynamic slots a view heap keeps for good, given what it keeps without the counter
/// (`fixed`): the heap view's, the loop report's, then the counter's. Pure.
pub const fn fixed_for(on: bool, sampler: bool, fixed: u32) -> u32 {
    if on && !sampler && fixed < 3 { 3 } else { fixed }
}

/// The hook in `descriptor/host.rs` (`HostHeap` made): `fixed` as it was, or with the switch on
/// for a view heap, the counter's slot kept too (and the translator told it may count).
// (Called only by the descriptor/host.rs hook, `research/speed-plan/exec/hooks/translator-tune.md`;
// the registry's hook pass removes this allow with it.)
#[allow(dead_code)]
pub(crate) fn fixed_slots(fixed: u32, sampler: bool) -> u32 {
    if sampler || !COUNT.on() {
        return fixed;
    }
    wc::set_reserved();
    fixed_for(true, sampler, fixed)
}

struct Made {
    buffer: ID3D12Resource,
    data: usize,
}

// SAFETY: D3D12 objects are free-threaded; `data` is a persistent mapping, only read volatile.
unsafe impl Send for Made {}
// SAFETY: as above.
unsafe impl Sync for Made {}

static MADE: OnceLock<Option<Made>> = OnceLock::new();

const BYTES: u64 = wc::DWORDS as u64 * 4;

fn made() -> Option<&'static Made> {
    MADE.get_or_init(|| {
        let (buffer, data) = crate::host::host()?.shared_buffer(crate::hostmem::Pool::Diagnostics, BYTES)?;
        // SAFETY: the mapping of a buffer of that many bytes.
        unsafe { std::ptr::write_bytes(data, 0, BYTES as usize) };
        crate::host::name(&buffer, || "amd speed plan: wave skip counts".into());
        Some(Made { buffer, data: data as usize })
    })
    .as_ref()
}

/// The hook in `descriptor/host.rs` (a view heap made, `first_dynamic` its first dynamic slot):
/// with the switch on, the counter buffer shown at its slot. Nothing otherwise.
// (As `fixed_slots`: the hook pass removes this allow.)
#[allow(dead_code)]
pub(crate) fn show(heap: &crate::descriptor::host::HostHeap, first_dynamic: u32) {
    if !COUNT.on() {
        return;
    }
    let slot = wc::count_slot();
    if first_dynamic + 2 != slot {
        tracing::warn!(first_dynamic, slot, "wave skip count: not shown in a view heap whose slots lie elsewhere (its counts are dropped)");
        return;
    }
    if let Some(made) = made() {
        heap.raw_uav_at(slot, &made.buffer, 0, BYTES);
    }
}

/// The host is made: with the switch on (an AMD card), the translator's note registered and the
/// switch said. Nothing otherwise.
pub fn start(is_amd: bool) {
    if !(is_amd && COUNT.on()) {
        return;
    }
    wc::set_note(note);
    tracing::info!(
        switch = wc::WAVE_COUNT,
        slot = wc::count_slot(),
        "wave skip count: armed (a53a's legacy-product selects with cones of {} or more), not a timed run",
        wc::MIN_CONE
    );
    mudskipper_blackbox::set_meta("amd.wave_skip_count", "armed, a53a not yet lowered");
}

/// The words of the "armed" line and event for a note.
pub fn armed_text(n: &wc::WaveCountNote) -> String {
    let cones: Vec<String> = n.counted.cones.iter().take(n.counted.found.min(wc::SITES)).map(|c| c.to_string()).collect();
    format!(
        "wave skip count: program {:016x} counted at {} sites (cones {}), lowerings {}",
        n.program,
        n.counted.found,
        cones.join(", "),
        n.lowerings
    )
}

fn note(n: &wc::WaveCountNote) {
    keep_cones(n);
    tracing::info!("{}", armed_text(n));
    if mudskipper_blackbox::running() {
        let c = n.counted.cones.map(u64::from);
        super::super::event(EVENT_ARMED, n.counted.found.min(0x7fff) as u16, [n.program, n.lowerings, c[0] | c[1] << 32, c[2] | c[3] << 32]);
        mudskipper_blackbox::set_meta("amd.wave_skip_count", &format!("a53a counted at {} sites", n.counted.found));
    }
}

/// A site's counts: lanes, lanes with `m == 0`, waves, waves whose every lane has `m == 0`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SiteCounts {
    pub lanes: u64,
    pub zero_lanes: u64,
    pub waves: u64,
    pub whole_waves: u64,
}

/// The counts of site `k` from the buffer's dwords (32-bit counts since the start). Pure.
pub fn site_counts(d: &[u32], k: usize) -> SiteCounts {
    let at = |c: usize| u64::from(d.get(k * wc::CELLS + c).copied().unwrap_or(0));
    SiteCounts { lanes: at(0), zero_lanes: at(1), waves: at(2), whole_waves: at(3) }
}

/// The log line of site `k`.
pub fn counts_text(k: usize, cone: u32, c: SiteCounts) -> String {
    let share = |a: u64, b: u64| if b == 0 { 0.0 } else { 100.0 * a as f64 / b as f64 };
    format!(
        "wave skip count: a53a site {k} (cone {cone} ops): waves {}, every lane m==0 {} ({:.2}%), lanes {}, m==0 lanes {} ({:.2}%)",
        c.waves,
        c.whole_waves,
        share(c.whole_waves, c.waves),
        c.lanes,
        c.zero_lanes,
        share(c.zero_lanes, c.lanes)
    )
}

/// The latest cones told (for the lines).
static CONES: [AtomicU64; wc::SITES] = [const { AtomicU64::new(0) }; wc::SITES];

/// This part's report (`CMAC_CARD_TIMES`, from the lane's `card_rows`): no rows (a counting run is
/// not timed); with the buffer made, one line and one event 723 per counted site.
pub fn card_rows(_frames: f64, _rows: &mut Vec<crate::amd_speed::CardRow>) {
    let Some(Some(made)) = MADE.get() else { return };
    let d: Vec<u32> = (0..wc::DWORDS as usize)
        // SAFETY: the mapping of DWORDS dwords; shaders add to it while it is read (a count read
        // in the middle of an add is the one before or after it).
        .map(|i| unsafe { (made.data as *const u32).add(i).read_volatile() })
        .collect();
    let lowered = wc::lowerings() > 0;
    for k in 0..wc::SITES {
        let c = site_counts(&d, k);
        if c.lanes == 0 && !(k == 0 && lowered) {
            continue;
        }
        let cone = CONES[k].load(Relaxed) as u32;
        tracing::info!("{}", counts_text(k, cone, c));
        if mudskipper_blackbox::running() {
            super::super::event(EVENT_COUNTS, k as u16, [c.waves, c.whole_waves, c.lanes, c.zero_lanes]);
        }
    }
}

/// Keeps the cones a note told, for the report's lines.
pub(crate) fn keep_cones(n: &wc::WaveCountNote) {
    for (k, c) in n.counted.cones.iter().enumerate() {
        CONES[k].store(u64::from(*c), Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_and_on_other_cards_no_slot_is_kept() {
        for fixed in [1, 2] {
            assert_eq!(fixed_for(false, false, fixed), fixed, "off: the heap as before");
            assert_eq!(fixed_for(false, true, fixed), fixed);
            assert_eq!(fixed_for(true, true, fixed), fixed, "a sampler heap never");
            assert_eq!(fixed_for(true, false, fixed), 3, "on: the counter's slot after the loop report's");
        }
        // The switch itself: off on another card whatever is set, so `fixed_slots` keeps `fixed`.
        assert!(!crate::amd_speed::on_for(true, false));
        crate::amd_speed::test_card(false, || {
            assert!(!crate::amd_speed::switch(wc::WAVE_COUNT));
            assert_eq!(fixed_slots(1, false), 1);
            assert_eq!(fixed_slots(2, false), 2);
        });
        assert_eq!(fixed_slots(1, true), 1, "a sampler heap: as before on any card");
    }

    #[test]
    fn the_codes_are_the_lanes_and_the_lines_read_the_cells() {
        for code in [EVENT_ARMED, EVENT_COUNTS] {
            assert!(crate::amd_speed::plan_code(code));
            assert_eq!(
                mudskipper_blackbox::schema::reserved_events::speed_plan_lane(code),
                mudskipper_blackbox::schema::reserved_events::speed_plan_lane(721)
            );
        }
        let d = [10, 4, 2, 1, 64, 64, 1, 1];
        assert_eq!(site_counts(&d, 0), SiteCounts { lanes: 10, zero_lanes: 4, waves: 2, whole_waves: 1 });
        assert_eq!(site_counts(&d, 1), SiteCounts { lanes: 64, zero_lanes: 64, waves: 1, whole_waves: 1 });
        assert_eq!(site_counts(&d, 3), SiteCounts::default(), "past the dwords: 0");
        let t = counts_text(0, 343, site_counts(&d, 0));
        assert!(t.starts_with("wave skip count: a53a site 0 (cone 343 ops): waves 2, every lane m==0 1 (50.00%)"), "{t}");
        let n = wc::WaveCountNote { program: wc::PROGRAM, counted: wc::Counted { found: 3, cones: [343, 343, 343, 0] }, lowerings: 1 };
        assert_eq!(armed_text(&n), "wave skip count: program a53a7977fe762268 counted at 3 sites (cones 343, 343, 343), lowerings 1");
    }
}
