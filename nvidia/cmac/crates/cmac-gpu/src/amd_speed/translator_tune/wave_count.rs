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
//! made exactly as before and no translation changes (the translator counts only once the host
//! has said the slot is kept).
//!
//! 2026-12-26 (the WSK fix, `research/speed-plan/exec/wsk-fix.md`). The first counting flight
//! read 0 waves at every site with a53a running. [`start`] now says the slot is kept, at the host's
//! start, before any pipeline is made: until then it was said only when the first view heap was
//! made ([`fixed_slots`]), and compute pipelines are made before that heap [measured: 57 to 256 of
//! them in each of the four tries], so a53a's key could be the stock key with the switch on and a
//! warm cache then served the stock program. Every view heap made with the switch on keeps the slot
//! ([`fixed_slots`] asks the same switch), so saying it early promises nothing the heaps do not
//! keep. The report also reads the translation's entry row (`wc::ENTRY`: lanes and waves that
//! start a53a) and the keys made with the count (`wc::keyed`), and says which of four things the
//! counts show ([`verdict`]), in its line, event 723 (`aux` 4: the entry row) and the meta.

use cmac_shader::emit::amd_speed::translator_tune::wave_count as wc;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use windows::Win32::Graphics::Direct3D12::ID3D12Resource;

/// Event 722: a lowering of a53a that counts. `aux` = sites found (at most 0x7fff); words: the
/// program's hash, lowerings that counted so far, the first two cones' sizes (low 32 bits: the
/// first), the next two.
pub const EVENT_ARMED: u16 = 722;

/// Event 723: a site's counts at a report, since the start. `aux` = the site (0-3); words: waves,
/// waves whose every lane has `m == 0`, lanes, lanes with `m == 0`. `aux` 4 (`wc::ENTRY`): the
/// entry row, words waves, [`verdict`]'s code, lanes, keys made with the count.
pub const EVENT_COUNTS: u16 = 723;

static COUNT: crate::amd_speed::Switch = crate::amd_speed::Switch::new(wc::WAVE_COUNT);

/// The first dynamic slots a view heap keeps for good, given what it keeps without the counter
/// (`fixed`): the heap view's, the loop report's, then the counter's. Pure.
pub const fn fixed_for(on: bool, sampler: bool, fixed: u32) -> u32 {
    if on && !sampler && fixed < 3 { 3 } else { fixed }
}

/// The hook in `descriptor/host.rs` (`HostHeap` made): `fixed` as it was, or with the switch on
/// for a view heap, the counter's slot kept too (and the translator told it may count).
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
    // (The WSK fix: kept from now on, before any pipeline is made, so every key of a53a takes the
    // count; every view heap made with the switch on keeps the slot, `fixed_slots`.)
    wc::set_reserved();
    wc::set_note(note);
    // (No slot here: it follows the view heap's limits, probed later; the report says it.)
    tracing::info!(
        switch = wc::WAVE_COUNT,
        "wave skip count: armed (a53a's legacy-product selects with cones of {} or more, and its entry), the slot kept from the start, not a timed run",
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
    let (keyed, lowered) = (wc::keyed(), wc::lowerings());
    // (The WSK fix: every site the last lowering found, even at 0, once a53a's key took the count:
    // a 0 is then a reading, not a line left out.)
    let shown = if keyed > 0 || lowered > 0 { (FOUND.load(Relaxed) as usize).clamp(1, wc::SITES) } else { 0 };
    let mut site_lanes = 0;
    for k in 0..wc::SITES {
        let c = site_counts(&d, k);
        site_lanes += c.lanes;
        if c.lanes == 0 && k >= shown {
            continue;
        }
        let cone = CONES[k].load(Relaxed) as u32;
        tracing::info!("{}", counts_text(k, cone, c));
        if mudskipper_blackbox::running() {
            super::super::event(EVENT_COUNTS, k as u16, [c.waves, c.whole_waves, c.lanes, c.zero_lanes]);
        }
    }
    let entry = site_counts(&d, wc::ENTRY);
    let v = verdict(keyed, lowered, entry.lanes, site_lanes);
    tracing::info!("{}", entry_text(entry, keyed, lowered, wc::count_slot(), v));
    if mudskipper_blackbox::running() {
        super::super::event(EVENT_COUNTS, wc::ENTRY as u16, [entry.waves, u64::from(v.code()), entry.lanes, keyed]);
        mudskipper_blackbox::set_meta("amd.wave_skip_count", &format!("{} (entry lanes {}, site lanes {site_lanes}, keys {keyed}, lowerings {lowered})", v.words(), entry.lanes));
    }
}

/// What a report's counts show (the WSK fix), in the order they are told apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// No key of a53a took the count and no lowering counted: a53a runs its stock program (or has
    /// not been made yet).
    NotKeyed,
    /// a53a's key took the count, yet no add reached the buffer, not even the entry's: the adds do
    /// not land where the host reads (the slot's view, the buffer, or the readback).
    EntryZero,
    /// The entry counts, the sites do not: a53a runs, but its counted selects are not reached in
    /// this run (a true zero for the wave-skip question).
    SitesNotReached,
    /// The sites count: the shares on the site lines are the answer.
    Counted,
}

impl Verdict {
    /// The code on event 723's entry row.
    pub const fn code(self) -> u16 {
        match self {
            Self::NotKeyed => 0,
            Self::EntryZero => 1,
            Self::SitesNotReached => 2,
            Self::Counted => 3,
        }
    }

    /// The words of the entry line and the meta.
    pub const fn words(self) -> &'static str {
        match self {
            Self::NotKeyed => "not keyed with the count (a53a runs its stock program)",
            Self::EntryZero => "keyed with the count, but no add reached the buffer, not even the entry's",
            Self::SitesNotReached => "a53a runs, its counted selects are not reached",
            Self::Counted => "counted",
        }
    }
}

/// [`Verdict`] from the keys made with the count, the lowerings that counted, the entry's lanes
/// and every site's lanes. Pure.
pub const fn verdict(keyed: u64, lowered: u64, entry_lanes: u64, site_lanes: u64) -> Verdict {
    if keyed == 0 && lowered == 0 {
        Verdict::NotKeyed
    } else if site_lanes > 0 {
        Verdict::Counted
    } else if entry_lanes == 0 {
        Verdict::EntryZero
    } else {
        Verdict::SitesNotReached
    }
}

/// The report's entry line.
pub fn entry_text(entry: SiteCounts, keyed: u64, lowered: u64, slot: u32, v: Verdict) -> String {
    format!(
        "wave skip count: a53a entry: waves {}, lanes {}; keys with the count {keyed}, lowerings {lowered}, slot {slot}: {}",
        entry.waves,
        entry.lanes,
        v.words()
    )
}

/// Sites the last counting lowering found (for the lines).
static FOUND: AtomicU64 = AtomicU64::new(0);

/// Keeps the cones a note told, for the report's lines.
pub(crate) fn keep_cones(n: &wc::WaveCountNote) {
    for (k, c) in n.counted.cones.iter().enumerate() {
        CONES[k].store(u64::from(*c), Relaxed);
    }
    FOUND.store(n.counted.found as u64, Relaxed);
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

    /// The WSK fix: the entry row sits past the sites' rows, and the four readings are told apart
    /// (the first flight's "keyed, lowered once, every site 0" is no longer a silent 0).
    #[test]
    fn the_entry_row_and_the_verdicts() {
        assert_eq!(wc::ENTRY, wc::SITES);
        assert_eq!(wc::DWORDS as usize, (wc::SITES + 1) * wc::CELLS);
        let mut d = vec![0u32; wc::DWORDS as usize];
        d[wc::ENTRY * wc::CELLS] = 640;
        d[wc::ENTRY * wc::CELLS + 2] = 10;
        assert_eq!(site_counts(&d, wc::ENTRY), SiteCounts { lanes: 640, zero_lanes: 0, waves: 10, whole_waves: 0 });
        assert_eq!(site_counts(&d, 0), SiteCounts::default(), "the entry's cells are not a site's");
        assert_eq!(verdict(0, 0, 0, 0), Verdict::NotKeyed);
        assert_eq!(verdict(0, 0, 640, 0), Verdict::NotKeyed, "no key took the count: whatever the buffer says");
        assert_eq!(verdict(1, 1, 0, 0), Verdict::EntryZero, "the first flight's reading");
        assert_eq!(verdict(1, 0, 0, 0), Verdict::EntryZero, "a cache hit of the counted key");
        assert_eq!(verdict(1, 1, 640, 0), Verdict::SitesNotReached);
        assert_eq!(verdict(1, 1, 640, 64), Verdict::Counted);
        let codes = [Verdict::NotKeyed, Verdict::EntryZero, Verdict::SitesNotReached, Verdict::Counted].map(Verdict::code);
        assert_eq!(codes, [0, 1, 2, 3]);
        let t = entry_text(site_counts(&d, wc::ENTRY), 2, 1, 606_785, Verdict::SitesNotReached);
        assert_eq!(
            t,
            "wave skip count: a53a entry: waves 10, lanes 640; keys with the count 2, lowerings 1, slot 606785: a53a runs, its counted selects are not reached"
        );
    }
}
