//! p12-s1 (2026-12-26): more render phases with a line by program, and the water gathers'
//! group counts. Counts only, behind `CMAC_AMD_W0_COUNTERS` on an AMD card
//! ([`super::super::w0::on`]); the group counts only in a diagnostics build, where the check of
//! records executed as made runs (`crate::indirect::record_check`).
//!
//! - **More area phases** ([`more_area_phase`]): `crate::cardzones`'s phase lines by program
//!   (`CMAC_CARD_TIMES`) also for render phases 17 (water surface), 18 (reflection map), 36 (sky
//!   and environment prepass), 33, 44 and 58, however light. Logged once
//!   (`w0 area phases (p12-s1, ...)`) with the black box's `amd.w0.area_phases` (810).
//! - **The gathers' groups** ([`GATHERS`]: 8bbcbda6008eaa37 and 915ed81ea580a276, indirect
//!   dispatches whose group count the card writes and nothing read back): the check of each of
//!   their records also adds, in the list's budget words from [`TAG_WORD0`], four words a
//!   gather: the dispatches checked, the groups they asked (x * y * z), those with no group, and
//!   the most groups in x one asked. The words come back with the budget's own
//!   (`crate::host`'s budget read, [`take_tag_words`]) and are said each diagnostics window
//!   (`w0 gather groups (p12-s1, ...)`, `amd.w0.gather_groups` (811), one event a gather).
//!
//! Off (the default, and always on another card): [`check_slot`] is `None`, so the check runs
//! the stock pipeline with the stock constants; [`budget_copy_bytes`] gives the stock length,
//! [`tag_zeros`] nothing and [`take_tag_words`] reads nothing. No command, value or atomic
//! changes.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::D3D12_WRITEBUFFERIMMEDIATE_PARAMETER;

/// `amd.w0.area_phases`: once, when [`MORE_AREA_PHASES`] first give a phase a line.
/// `p` = `[the phases as bits (bit n: phase n), 0, 0, 0]`, `aux` 0.
pub const CODE_AREA_PHASES: u16 = 810;

/// `amd.w0.gather_groups`: each diagnostics window, one event a gather of [`GATHERS`] that was
/// checked. `aux` = its place | frames << 3; `p` = `[dispatches, groups, dispatches with no
/// group (each ×10 a frame), the most groups in x one asked]`.
pub const CODE_GATHER_GROUPS: u16 = 811;

// ---------------------------------------------------------------------------------------------
// More area phases

/// The render phases that also get a line by program, however light, with the counters on:
/// water surface 17, reflection map 18, sky and environment prepass 36, and 33, 44, 58.
pub const MORE_AREA_PHASES: [u32; 6] = [17, 18, 33, 36, 44, 58];

/// Whether render phase `n` is one of [`MORE_AREA_PHASES`] and the counters are `on`. Pure.
pub fn more_area_phase_for(on: bool, n: u32) -> bool {
    on && MORE_AREA_PHASES.contains(&n)
}

static AREA_SAID: AtomicBool = AtomicBool::new(false);

/// `crate::cardzones`'s `area_phase`: whether render phase `n` gets a line by program for
/// p12-s1 (never while the counters are off, or on another card).
pub fn more_area_phase(n: u32) -> bool {
    let more = more_area_phase_for(super::super::w0::on(), n);
    if more && !AREA_SAID.swap(true, Relaxed) {
        crate::overlay::record::logged("W0", area_line());
        if mudskipper_blackbox::running() {
            super::super::event(CODE_AREA_PHASES, 0, [area_bits(), 0, 0, 0]);
        }
    }
    more
}

/// [`MORE_AREA_PHASES`] as bits.
fn area_bits() -> u64 {
    MORE_AREA_PHASES.iter().fold(0, |b, &n| b | 1 << n)
}

fn area_line() -> String {
    let phases: Vec<String> = MORE_AREA_PHASES.iter().map(u32::to_string).collect();
    format!(
        "w0 area phases (p12-s1, CMAC_AMD_W0_COUNTERS): render phases {} also get a line by program (CMAC_CARD_TIMES), \
         however light",
        phases.join(", ")
    )
}

// ---------------------------------------------------------------------------------------------
// The gathers' groups

/// The gathers whose groups are counted: the check's tag (the hash's first eight digits,
/// `crate::indirect::PipelineFlags::check_tag`) and the hash.
pub const GATHERS: [(u32, &str); 2] = [(0x8bbc_bda6, "8bbcbda6008eaa37"), (0x915e_d81e, "915ed81ea580a276")];

/// The first budget word of the gathers' counts (the stock words are 0 to 9).
pub const TAG_WORD0: usize = 10;
/// Words a gather: dispatches, groups, dispatches with no group, the most groups in x.
pub const TAG_WORDS_EACH: usize = 4;
/// All the gathers' words.
pub const TAG_WORDS: usize = GATHERS.len() * TAG_WORDS_EACH;
const _: () = assert!((TAG_WORD0 + TAG_WORDS) * 4 <= 256, "inside the list's 256-byte budget");

/// The bit of the check's `has_count` above which the gather's place + 1 goes.
const SLOT_SHIFT: u32 = 8;

/// Whether the gathers are counted: a diagnostics build, the counters on (an AMD card).
fn tags_on() -> bool {
    cfg!(feature = "diagnostics") && super::super::w0::on()
}

/// The place in [`GATHERS`] of the check's `tag` while `on`. Pure.
pub fn check_slot_for(on: bool, tag: u32) -> Option<usize> {
    if !on {
        return None;
    }
    GATHERS.iter().position(|&(t, _)| t == tag)
}

/// `crate::indirect::record_check`: the place of the gather the check is of, `None` off.
pub fn check_slot(tag: u32) -> Option<usize> {
    check_slot_for(tags_on(), tag)
}

/// The check's `has_count`: `check` alone (the stock constants) without a place, else with the
/// place + 1 in the bits from [`SLOT_SHIFT`]. Pure.
pub const fn check_how(check: u32, slot: Option<usize>) -> u32 {
    match slot {
        Some(s) => check | ((s as u32 + 1) << SLOT_SHIFT),
        None => check,
    }
}

/// The line of the stock clamp source after which the counting goes (the check's own).
const ANCHOR: &str = "            InterlockedMax(budget[8], given.x, was);\n";

/// The stock clamp source `stock` with the gathers' counting in its check (the check
/// pipeline of `crate::indirect::tagged_check`; the stock clamp keeps `stock`). `None` if the
/// anchor is not there exactly once.
pub fn check_source(stock: &str) -> Option<String> {
    if stock.matches(ANCHOR).count() != 1 {
        return None;
    }
    let counting = format!(
        "            // p12-s1 (CMAC_AMD_W0_COUNTERS): bits {SLOT_SHIFT} up, a named gather's place + 1; its \
         {TAG_WORDS_EACH} words\n            // from word {TAG_WORD0}: dispatches, groups, those with no group, the most in x.\n            \
         uint tag_slot = has_count >> {SLOT_SHIFT}u;\n            if (tag_slot != 0u && tag_slot <= {n}u) {{\n                \
         uint w = {TAG_WORD0}u + (tag_slot - 1u) * {TAG_WORDS_EACH}u;\n                \
         uint3 g = min(given, uint3(1048576u, 1024u, 1024u));\n                uint yz = g.y * g.z;\n                \
         uint total = yz == 0u ? 0u : min(g.x, 16777216u / yz) * yz;\n                \
         InterlockedAdd(budget[w], 1u, was);\n                InterlockedAdd(budget[w + 1u], total, was);\n                \
         if (total == 0u) {{\n                    InterlockedAdd(budget[w + 2u], 1u, was);\n                }}\n                \
         InterlockedMax(budget[w + 3u], given.x, was);\n            }}\n",
        n = GATHERS.len(),
    );
    Some(stock.replacen(ANCHOR, &format!("{ANCHOR}{counting}"), 1))
}

/// The bytes of the budget the list copies back from the card's copy: `stock`, or with the
/// gathers' words while `on`. Pure.
pub fn budget_copy_for(on: bool, stock: u64) -> u64 {
    if on { stock.max(((TAG_WORD0 + TAG_WORDS) * 4) as u64) } else { stock }
}

/// The bytes to copy back, with p12-g2's words (`super::empty`) too while `empty_on`. Pure.
pub fn budget_copy_with(tags: bool, empty_on: bool, stock: u64) -> u64 {
    let b = budget_copy_for(tags, stock);
    if empty_on { b.max(super::empty::END_BYTES) } else { b }
}

/// `crate::host`'s `card_budget_out`: the bytes to copy back (`stock` off). With
/// `CMAC_AMD_W0_COUNTERS` on an AMD card, p12-g2's words too, in every build.
pub fn budget_copy_bytes(stock: u64) -> u64 {
    budget_copy_with(tags_on(), super::super::w0::on(), stock)
}

/// The zeroing of the gathers' words of the card's copy of the budget at `at` while `on`
/// (`None` off). Pure.
pub fn tag_zeros_for(on: bool, at: u64) -> Option<[D3D12_WRITEBUFFERIMMEDIATE_PARAMETER; TAG_WORDS]> {
    on.then(|| {
        std::array::from_fn(|k| D3D12_WRITEBUFFERIMMEDIATE_PARAMETER {
            Dest: at + ((TAG_WORD0 + k) * 4) as u64,
            Value: 0,
        })
    })
}

/// The words to zero at `at`: the gathers' while `tags`, p12-g2's (`super::empty`) while
/// `empty_on`; `None` with neither. Pure.
pub fn zeros_with(tags: bool, empty_on: bool, at: u64) -> Option<Vec<D3D12_WRITEBUFFERIMMEDIATE_PARAMETER>> {
    let mut z: Vec<_> = tag_zeros_for(tags, at).map(Vec::from).unwrap_or_default();
    if empty_on {
        let w0 = super::empty::WORD0;
        z.extend(
            (0..super::empty::WORDS)
                .map(|k| D3D12_WRITEBUFFERIMMEDIATE_PARAMETER { Dest: at + ((w0 + k) * 4) as u64, Value: 0 }),
        );
    }
    (!z.is_empty()).then_some(z)
}

/// `crate::host`'s `zero_card_budget`: the gathers' words (diagnostics) and p12-g2's (every
/// build) to zero too, `None` off.
pub fn tag_zeros(at: u64) -> Option<Vec<D3D12_WRITEBUFFERIMMEDIATE_PARAMETER>> {
    zeros_with(tags_on(), super::super::w0::on(), at)
}

/// Since the last window: each gather's dispatches, groups, dispatches with no group, the most
/// groups in x.
static GATHER_COUNTS: [[AtomicU64; TAG_WORDS_EACH]; GATHERS.len()] =
    [const { [const { AtomicU64::new(0) }; TAG_WORDS_EACH] }; GATHERS.len()];

/// The gathers' words of a list's last run, `words` (the budget's words from 0), added to the
/// window's counts and zeroed, while `on`; nothing read or written off. Pure but for the counts.
pub fn take_words_for(on: bool, words: &mut [u32]) {
    if !on || words.len() < TAG_WORD0 + TAG_WORDS {
        return;
    }
    for (g, counts) in GATHER_COUNTS.iter().enumerate() {
        let at = TAG_WORD0 + g * TAG_WORDS_EACH;
        for (k, c) in counts.iter().enumerate() {
            let w = u64::from(std::mem::take(&mut words[at + k]));
            if k == 3 {
                c.fetch_max(w, Relaxed);
            } else {
                c.fetch_add(w, Relaxed);
            }
        }
    }
}

/// `crate::host`'s read of the budget's mapped words at a list's submission: the gathers' words,
/// taken and zeroed; off, nothing is read or written.
///
/// # Safety
/// `words` points to the list's 256-byte mapped budget (64 words), which nothing else touches
/// while this runs (its read before the list runs again).
pub unsafe fn take_tag_words(words: *mut u32) {
    let (tags, empty_on) = (tags_on(), super::super::w0::on());
    if !tags && !empty_on {
        return;
    }
    // SAFETY: the caller's: 64 live words of the list's own.
    let words = unsafe { std::slice::from_raw_parts_mut(words, 64) };
    take_words_for(tags, words);
    // p12-g2's words (`super::empty`), in every build.
    super::empty::take_words_for(empty_on, words);
}

/// A window's counts of one gather.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GatherSnap {
    pub dispatches: u64,
    pub groups: u64,
    pub empty: u64,
    pub most_x: u64,
}

fn take_counts() -> [GatherSnap; GATHERS.len()] {
    GATHER_COUNTS.each_ref().map(|c| {
        let [d, g, e, m] = c.each_ref().map(|a| a.swap(0, Relaxed));
        GatherSnap { dispatches: d, groups: g, empty: e, most_x: m }
    })
}

/// The window's line of the gathers' groups, `None` if none was checked.
pub fn gather_line(s: &[GatherSnap; GATHERS.len()], frames: f64) -> Option<String> {
    if s.iter().all(|g| g.dispatches == 0) {
        return None;
    }
    let f = frames.max(1.0);
    let parts: Vec<String> = s
        .iter()
        .zip(GATHERS)
        .map(|(g, (_, hash))| {
            format!(
                "{hash} {:.1} dispatches, {:.1} groups ({:.0} a dispatch), {:.1} with no group, the most in x {}",
                g.dispatches as f64 / f,
                g.groups as f64 / f,
                g.groups as f64 / g.dispatches.max(1) as f64,
                g.empty as f64 / f,
                g.most_x,
            )
        })
        .collect();
    Some(format!(
        "w0 gather groups (p12-s1, CMAC_AMD_W0_COUNTERS, diagnostics) over {frames:.0} frames, a frame (the groups the \
         card wrote, as each check read them): {}",
        parts.join("; ")
    ))
}

/// The window's events: one a gather that was checked ([`CODE_GATHER_GROUPS`]).
pub fn gather_events(s: &[GatherSnap; GATHERS.len()], frames: u64) -> Vec<(u16, [u64; 4])> {
    use crate::cutdiag::x10;
    s.iter()
        .enumerate()
        .filter(|(_, g)| g.dispatches > 0)
        .map(|(i, g)| {
            let aux = i as u16 | (frames.min(0xFFF) as u16) << 3;
            (aux, [x10(g.dispatches, frames), x10(g.groups, frames), x10(g.empty, frames), g.most_x])
        })
        .collect()
}

/// `crate::draw`'s diagnostics window (`split_report`): the gathers' line and events, then the
/// counts start again. Nothing while off.
pub fn gather_report(frames: f64) {
    if !tags_on() {
        return;
    }
    let s = take_counts();
    let Some(line) = gather_line(&s, frames) else { return };
    crate::overlay::record::logged("W0", line);
    if mudskipper_blackbox::running() {
        for (aux, p) in gather_events(&s, frames.round() as u64) {
            super::super::event(CODE_GATHER_GROUPS, aux, p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn more_area_phases_only_while_on() {
        for n in MORE_AREA_PHASES {
            assert!(more_area_phase_for(true, n));
            assert!(!more_area_phase_for(false, n));
        }
        assert!(!more_area_phase_for(true, 11), "an area phase of the stock list is not counted twice");
        assert!(!more_area_phase_for(true, 12));
        assert_eq!(area_bits(), 1 << 17 | 1 << 18 | 1 << 33 | 1 << 36 | 1 << 44 | 1 << 58);
        assert!(area_line().contains("17, 18, 33, 36, 44, 58"));
    }

    #[test]
    fn the_gathers_slots_and_constants() {
        assert_eq!(check_slot_for(true, 0x8bbc_bda6), Some(0));
        assert_eq!(check_slot_for(true, 0x915e_d81e), Some(1));
        assert_eq!(check_slot_for(true, 0x1234_5678), None);
        assert_eq!(check_slot_for(false, 0x8bbc_bda6), None);
        assert_eq!(check_how(8, None), 8, "the stock constants");
        assert_eq!(check_how(8, Some(0)), 8 | 1 << 8);
        assert_eq!(check_how(8, Some(1)), 8 | 2 << 8);
        // (Clear of the stock bits 0-3 and the hoist's bit 7.)
        assert_eq!(check_how(0, Some(1)) & 0xFF, 0);
        for (tag, hash) in GATHERS {
            assert_eq!(u32::from_str_radix(&hash[..8], 16).unwrap(), tag, "the tag is the hash's first eight digits");
        }
    }

    #[test]
    fn the_check_source_adds_the_counting_alone() {
        let stock = format!("a\n{ANCHOR}b\n");
        let source = check_source(&stock).expect("the anchor once");
        assert!(source.starts_with(&format!("a\n{ANCHOR}")));
        assert!(source.ends_with("b\n"));
        assert!(source.contains("uint tag_slot = has_count >> 8u;"));
        assert!(source.contains("tag_slot <= 2u"));
        assert!(source.contains("uint w = 10u + (tag_slot - 1u) * 4u;"));
        assert_eq!(check_source("none"), None);
        assert_eq!(check_source(&format!("{ANCHOR}{ANCHOR}")), None);
    }

    #[test]
    fn p12_g2_words_ride_the_budget_hooks() {
        assert_eq!(budget_copy_with(false, false, 40), 40, "off: the stock bytes");
        assert_eq!(budget_copy_with(false, true, 40), 240);
        assert_eq!(budget_copy_with(true, true, 40), 240);
        assert_eq!(budget_copy_with(true, false, 40), 72);
        assert!(zeros_with(false, false, 0x1000).is_none(), "off: no command");
        let z = zeros_with(false, true, 0x1000).unwrap();
        assert_eq!(z.len(), 42);
        assert_eq!(z[0].Dest, 0x1000 + 72);
        assert_eq!(z[7].Dest, 0x1000 + 100);
        assert_eq!(z[41].Dest, 0x1000 + 236);
        assert_eq!(zeros_with(true, true, 0x1000).unwrap().len(), 50);
    }

    #[test]
    fn the_budget_words_off_and_on() {
        assert_eq!(budget_copy_for(false, 40), 40);
        assert_eq!(budget_copy_for(true, 40), 72);
        assert!(tag_zeros_for(false, 0x1000).is_none());
        let z = tag_zeros_for(true, 0x1000).unwrap();
        assert_eq!(z[0].Dest, 0x1000 + 40);
        assert_eq!(z[TAG_WORDS - 1].Dest, 0x1000 + 68);
        assert!(z.iter().all(|p| p.Value == 0));
    }

    #[test]
    fn words_taken_and_said() {
        // One test touches the counts (process-wide), so no other test races it.
        let _ = take_counts();
        let mut words = [7u32; 64];
        take_words_for(false, &mut words);
        assert_eq!(words, [7; 64], "off: nothing read or written");
        assert_eq!(take_counts(), [GatherSnap::default(); 2]);
        words[10..18].copy_from_slice(&[2, 18_000, 0, 9_000, 1, 0, 1, 0]);
        take_words_for(true, &mut words);
        assert!(words[10..18].iter().all(|&w| w == 0), "zeroed");
        assert_eq!(words[9], 7, "the stock words untouched");
        words[13] = 9_100;
        take_words_for(true, &mut words);
        let s = take_counts();
        assert_eq!(s[0], GatherSnap { dispatches: 2, groups: 18_000, empty: 0, most_x: 9_100 });
        assert_eq!(s[1], GatherSnap { dispatches: 1, groups: 0, empty: 1, most_x: 0 });
        let line = gather_line(&s, 2.0).unwrap();
        assert!(line.contains("8bbcbda6008eaa37 1.0 dispatches, 9000.0 groups (9000 a dispatch)"), "{line}");
        assert!(line.contains("915ed81ea580a276 0.5 dispatches, 0.0 groups (0 a dispatch), 0.5 with no group"), "{line}");
        let ev = gather_events(&s, 2);
        assert_eq!(ev, vec![(2 << 3, [10, 90_000, 0, 9_100]), (1 | 2 << 3, [5, 0, 5, 0])]);
        assert!(gather_line(&[GatherSnap::default(); 2], 300.0).is_none());
        assert!(super::super::super::plan_code(CODE_AREA_PHASES));
        assert!(super::super::super::plan_code(CODE_GATHER_GROUPS));
    }

    #[test]
    fn off_another_card_nothing_changes() {
        // The NVIDIA (any other card) path and the unset switch: the stock check pipeline and
        // constants, the stock budget copy, no zeroing, no words read, no phase lines added.
        for amd in [false, true] {
            super::super::super::test_card(amd, || {
                assert!(!super::super::super::w0::on(), "CMAC_AMD_W0_COUNTERS is never set in tests");
                assert_eq!(check_slot(0x8bbc_bda6), None);
                assert_eq!(check_how(8, check_slot(0x915e_d81e)), 8);
                assert_eq!(budget_copy_bytes(40), 40);
                assert!(tag_zeros(0x1000).is_none());
                for n in MORE_AREA_PHASES {
                    assert!(!more_area_phase(n));
                }
                let mut words = [5u32; 64];
                // SAFETY: 64 words of ours.
                unsafe { take_tag_words(words.as_mut_ptr()) };
                assert_eq!(words, [5; 64]);
            });
        }
    }
}
