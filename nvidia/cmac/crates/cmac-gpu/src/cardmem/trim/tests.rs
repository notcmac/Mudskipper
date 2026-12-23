//! After LARP More Better v0.8.1's `cardmem/trim/tests.rs` (GPL-3.0-or-later),
//! with the rules that are ours (2026-12-22).

use super::rules::{self, *};
use super::{Gone, Sources, State, rule_of, step};

const GIB: u64 = 1 << 30;
const MB: u64 = 1 << 20;

fn at(frames: u64, seconds: u64) -> u64 {
    (frames << 32) | (seconds * 10)
}

const NOW: u64 = (1_000_000 << 32) | 100_000;

fn old(kind: Kind, n: u64, seconds: u64) -> Candidate {
    Candidate { kind, key: [n, 0], used: NOW - at(seconds * 60, seconds), bytes: 64 * MB, held: false, back: false }
}

/// Answers with what it has, and notes what was asked.
struct Fake {
    have: Vec<Candidate>,
    offers: u32,
    went: Vec<Candidate>,
}

impl Sources for Fake {
    fn now(&self) -> u64 {
        NOW
    }

    fn offer(&mut self, _ms: u64, _frames: u64, out: &mut Vec<Candidate>) {
        self.offers += 1;
        out.extend(&self.have);
    }

    fn let_go(&mut self, _kind: Kind, chosen: &[Candidate]) -> Gone {
        self.went.extend(chosen);
        Gone { objects: chosen.len() as u64, bytes: chosen.iter().map(|c| c.bytes).sum(), retired: Vec::new() }
    }
}

#[test]
fn the_switch_is_on_unless_turned_off() {
    assert_eq!(rule_of(None), Rule::ByCard);
    assert_eq!(rule_of(Some("1")), Rule::ByCard);
    assert_eq!(rule_of(Some("0")), Rule::Off);
    assert_eq!(rule_of(Some("lmb")), Rule::Everywhere);
}

/// The highest use seen on the owner's card (11,873 MB), on the smallest
/// budget seen (13,299 MB): no source is asked, nothing goes.
#[test]
fn a_card_with_room_is_not_even_looked_through() {
    let load = Load { used: 11_873 * MB, budget: 13_299 * MB };
    let mut state = State::new();
    let mut fake = Fake { have: vec![old(Kind::Buffer, 1, 600)], offers: 0, went: Vec::new() };
    for _ in 0..1000 {
        step(&mut state, Rule::ByCard, Some(load), &mut fake, false, 0);
    }
    assert_eq!((fake.offers, fake.went.len()), (0, 0));
    // The source's own steps would have been at it.
    assert!(rules::goal(Rule::Everywhere, &load, rules::tier(Rule::Everywhere, &load, Tier::Calm)) > 0);
}

#[test]
fn a_roomy_card_past_its_line_gives_back_only_what_is_past_it() {
    let budget = 14 * GIB;
    let line = Load { used: 0, budget }.target() - budget / 16;
    let load = Load { used: line + 100 * MB, budget };
    let tier = rules::tier(Rule::ByCard, &load, Tier::Calm);
    assert!(tier >= Tier::Critical);
    assert_eq!(rules::goal(Rule::ByCard, &load, tier), 100 * MB);
}

#[test]
fn a_small_card_steps_as_the_source_does() {
    let budget = 7 * GIB;
    for (pct, tier) in [(50, Tier::Calm), (71, Tier::Steady), (81, Tier::Warm), (89, Tier::Critical), (101, Tier::Over)] {
        let load = Load { used: budget / 100 * pct, budget };
        assert_eq!(rules::tier(Rule::ByCard, &load, Tier::Calm), tier, "{pct}%");
        assert_eq!(rules::goal(Rule::ByCard, &load, tier) > 0, tier != Tier::Calm);
        assert_eq!(rules::tier(Rule::Off, &load, tier), Tier::Calm);
        assert_eq!(rules::goal(Rule::Off, &load, tier), 0);
    }
    // Down only once four hundredths under the step's entry; over the budget until at the target again.
    assert_eq!(rules::tier(Rule::ByCard, &Load { used: budget / 100 * 77, budget }, Tier::Warm), Tier::Warm);
    assert_eq!(rules::tier(Rule::ByCard, &Load { used: budget / 100 * 75, budget }, Tier::Warm), Tier::Steady);
    assert_eq!(rules::tier(Rule::ByCard, &Load { used: budget - MB, budget }, Tier::Over), Tier::Over);
    // A budget of zero says nothing.
    assert_eq!(rules::tier(Rule::Everywhere, &Load { used: GIB, budget: 0 }, Tier::Over), Tier::Calm);
}

#[test]
fn what_is_held_or_was_used_lately_stays_and_the_oldest_goes_first() {
    let held = Candidate { held: true, ..old(Kind::Buffer, 1, 9_000) };
    let young = old(Kind::Buffer, 2, 3);
    let back = Candidate { back: true, ..old(Kind::Buffer, 3, 30) };
    let (a, b) = (old(Kind::Buffer, 4, 40), old(Kind::Buffer, 5, 400));
    let chosen = choose(Rule::ByCard, &[held, young, back, a, b], NOW, Tier::Critical, 1, GIB);
    assert_eq!(chosen.iter().map(|c| c.key[0]).collect::<Vec<_>>(), [5, 4]);
    // No more than asked for.
    assert_eq!(choose(Rule::ByCard, &[a, b], NOW, Tier::Critical, 1, 1).len(), 1);
    assert!(choose(Rule::ByCard, &[a, b], NOW, Tier::Critical, 1, 0).is_empty());
}

#[test]
fn kept_mip_textures_go_here_over_the_budget_only() {
    let kept = [old(Kind::Mips, 1, 400)];
    assert!(choose(Rule::ByCard, &kept, NOW, Tier::Critical, 1, GIB).is_empty());
    assert_eq!(choose(Rule::ByCard, &kept, NOW, Tier::Over, 1, GIB).len(), 1);
    assert_eq!(choose(Rule::Everywhere, &kept, NOW, Tier::Critical, 1, GIB).len(), 1);
}

#[test]
fn early_returns_double_the_wait_and_quiet_halves_it() {
    assert_eq!(stretch(1, 16, 4, 0), (2, false));
    assert_eq!(stretch(4, 16, 16, 0), (4, false));
    assert_eq!(stretch(2, 100, 4, 0), (2, false));
    assert_eq!(stretch(4, 0, 0, EASE_S), (2, true));
    assert_eq!(stretch(1, 0, 0, EASE_S), (1, false));
}
