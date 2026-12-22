//! Lane gpu-clocks (2026-12-22): the card's clocks against the slow launch.
//!
//! About one launch in eleven runs the card some 14 % slower for the whole
//! session with the same work; the top suspect is the clock or power state
//! the driver chose at the start, the next another program taking the
//! card's time. `card_clocks_slow_start` (590), from event 703
//! (`card_clocks`, once a second, `MUD_CARD_CLOCKS`): the median core and
//! memory clock of the first [`EARLY_S`] seconds in the world against the
//! session's own later median and against the card's maximum. Warns when
//! either early median is more than [`SLOW`] under either, or when other
//! programs kept the 3D engine busy [`OTHERS_PERMILLE`] ‰ or more.

use super::{Severity, Verdict, View};
use crate::payload::{unpack_u16x4, unpack_u32x2};
use crate::schema::{EventKind, EventRec};

/// The first seconds in the world, the window looked at.
pub const EARLY_S: u64 = 30;
/// The fraction a median may stand under its reference before the flag.
pub const SLOW: f64 = 0.10;
/// Later seconds needed for the session's own later median.
pub const LATER_MIN: usize = 10;
/// Other programs' share of the 3D engine (‰, median) that warns.
pub const OTHERS_PERMILLE: u64 = 50;

/// One second's reading, from event 703.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Sec {
    world_s: u64,
    core: u64,
    core_max: u64,
    memory: u64,
    memory_max: u64,
    /// Other programs' busy ‰ (every program's less ours), if read.
    others: Option<u64>,
}

fn sec(e: &EventRec) -> Option<Sec> {
    let [core, core_max] = unpack_u32x2(e.p[0]);
    let [memory, memory_max] = unpack_u32x2(e.p[1]);
    let [all, ours, _, _] = unpack_u16x4(e.p[2]);
    let [world_s, _] = unpack_u32x2(e.p[3]);
    (world_s != 0xFFFF_FFFF).then_some(Sec {
        world_s,
        core,
        core_max,
        memory,
        memory_max,
        others: (all != 0xFFFF && ours != 0xFFFF).then(|| all.saturating_sub(ours)),
    })
}

/// The median of the non-zero values (0: none).
fn median(mut v: Vec<u64>) -> u64 {
    v.retain(|&x| x > 0);
    if v.is_empty() {
        return 0;
    }
    v.sort_unstable();
    v[v.len() / 2]
}

/// Whether `early` stands more than [`SLOW`] under `reference` (both read).
fn under(early: u64, reference: u64) -> bool {
    early > 0 && reference > 0 && (early as f64) < reference as f64 * (1.0 - SLOW)
}

/// `x` as a percent under `reference`.
fn pct_under(x: u64, reference: u64) -> f64 {
    if reference == 0 { 0.0 } else { 100.0 * (1.0 - x as f64 / reference as f64) }
}

/// `card_clocks_slow_start` (590).
pub fn card_clocks_slow_start(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::CardClocks).collect();
    if events.is_empty() {
        return Vec::new();
    }
    let world: Vec<(&EventRec, Sec)> = events.iter().filter_map(|e| sec(e).map(|s| (*e, s))).collect();
    let early: Vec<&(&EventRec, Sec)> = world.iter().filter(|(_, s)| s.world_s < EARLY_S).collect();
    let later: Vec<&(&EventRec, Sec)> = world.iter().filter(|(_, s)| s.world_s >= EARLY_S).collect();
    let read_us = events.iter().map(|e| u64::from(e.aux & crate::schema::AUX_FRAMES)).max().unwrap_or(0);
    if early.is_empty() {
        let last = events.last().map(|e| unpack_u32x2(e.p[0])).unwrap_or_default();
        let mut v = Verdict::new(
            Severity::Info,
            format!(
                "Card clocks: {} seconds read, none in the world (core {} MHz of {} at the last); the read took at most {read_us} µs",
                events.len(),
                last[0],
                last[1]
            ),
        );
        v.what = "The card's clocks are read once a second (MUD_CARD_CLOCKS); the slow-start check needs seconds in the world.".into();
        v.cause = "the session ended before the world, or the world's first frame was not seen".into();
        v.confidence = 0.5;
        v.key = "card:card_clocks_slow_start".into();
        return vec![v];
    }
    let m = |of: &[&(&EventRec, Sec)], f: fn(&Sec) -> u64| median(of.iter().map(|(_, s)| f(s)).collect());
    let (e_core, e_mem) = (m(&early, |s| s.core), m(&early, |s| s.memory));
    let (core_max, mem_max) = (m(&early, |s| s.core_max).max(m(&later, |s| s.core_max)), m(&early, |s| s.memory_max).max(m(&later, |s| s.memory_max)));
    let enough = later.len() >= LATER_MIN;
    let (l_core, l_mem) = if enough { (m(&later, |s| s.core), m(&later, |s| s.memory)) } else { (0, 0) };
    let mut others: Vec<u64> = world.iter().filter_map(|(_, s)| s.others).collect();
    others.sort_unstable();
    let others_median = others.get(others.len() / 2).copied();
    let mut flags: Vec<String> = Vec::new();
    if under(e_core, l_core) {
        flags.push(format!("core {:.0}% under the later median", pct_under(e_core, l_core)));
    }
    if under(e_core, core_max) {
        flags.push(format!("core {:.0}% under the max", pct_under(e_core, core_max)));
    }
    if under(e_mem, l_mem) {
        flags.push(format!("memory {:.0}% under the later median", pct_under(e_mem, l_mem)));
    }
    if under(e_mem, mem_max) {
        flags.push(format!("memory {:.0}% under the max", pct_under(e_mem, mem_max)));
    }
    let busy_others = others_median.is_some_and(|o| o >= OTHERS_PERMILLE);
    let later_words = if enough {
        format!("later {l_core} MHz core, {l_mem} MHz memory ({} s)", later.len())
    } else {
        format!("no later median (only {} s after the first {EARLY_S} s)", later.len())
    };
    let others_words = others_median.map_or_else(String::new, |o| format!("; other programs kept the 3D engine {:.1}% busy (median)", o as f64 / 10.0));
    let title = format!(
        "Card clocks{}: the first {EARLY_S} s in the world core {e_core} MHz (max {core_max}), memory {e_mem} MHz (max {mem_max}); \
         {later_words}{others_words}",
        if flags.is_empty() { "" } else { " SLOW START" },
    );
    let mut v = Verdict::new(if flags.is_empty() && !busy_others { Severity::Info } else { Severity::Warning }, title);
    v.what = format!(
        "Medians of event 703 (MUD_CARD_CLOCKS, once a second from the kernel's counters): {} seconds in the world, {} of them in the \
         first {EARLY_S} s; flagged when an early median stands more than {:.0}% under the session's own later median or the card's \
         maximum{}. The read took at most {read_us} µs.",
        world.len(),
        early.len(),
        SLOW * 100.0,
        if flags.is_empty() { String::new() } else { format!(" ({})", flags.join(", ")) },
    );
    v.cause = if !flags.is_empty() {
        "the driver ran the card at a lower clock or power state from the start: the slow launch's top suspect (same work, the card \
         slower). Do not average this launch into A/B results"
            .into()
    } else if busy_others {
        "another program took the 3D engine's time: the card ran shared".into()
    } else {
        "the clocks held: a slow launch here is not the clocks".into()
    };
    if !flags.is_empty() {
        v.next.push("compare with a normal launch's line: if every launch flags 'under the max' alone, the max is the boost ceiling, not the gaming clock".into());
    }
    if busy_others {
        v.next.push("name the program: Task Manager's GPU column, or the card_others event (573)'s note".into());
    }
    v.confidence = if flags.is_empty() { 0.6 } else { 0.7 };
    let cited: Vec<&EventRec> = early.iter().map(|(e, _)| *e).collect();
    if let (Some(first), Some(last)) = (cited.first(), cited.last()) {
        v.frames = (u64::from(first.frame), u64::from(last.frame));
        v.us = (first.us, last.us);
    }
    v.events = cited.iter().take(8).map(|e| e.id).collect();
    v.key = "card:card_clocks_slow_start".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;
    use crate::payload::{pack_u16x4, pack_u32x2};

    /// A second `world_s` in the world (`None`: before it).
    fn ev(id: u64, world_s: Option<u64>, core: u64, memory: u64, busy: (u64, u64)) -> EventRec {
        EventRec {
            id,
            us: id * 1_000_000,
            frame: (id * 55) as u32,
            kind: EventKind::CardClocks as u16,
            aux: 40,
            p: [
                pack_u32x2(core, 2600),
                pack_u32x2(memory, 2500),
                pack_u16x4(busy.0, busy.1, 900, 650),
                pack_u32x2(world_s.unwrap_or(0xFFFF_FFFF), 1050),
            ],
            ..Default::default()
        }
    }

    fn view<'a>(e: &'a [EventRec]) -> View<'a> {
        View { frames: &[], events: e, history: &[], source: Source::None, online: false }
    }

    /// 10 s of menus, then `n` s in the world: `early` clocks the first 30.
    fn session(n: u64, early: (u64, u64), later: (u64, u64), busy: (u64, u64)) -> Vec<EventRec> {
        let mut e: Vec<EventRec> = (0..10).map(|i| ev(i + 1, None, 800, 400, (100, 90))).collect();
        for s in 0..n {
            let (c, m) = if s < EARLY_S { early } else { later };
            e.push(ev(11 + s, Some(s), c, m, busy));
        }
        e
    }

    #[test]
    fn nothing_without_events() {
        assert!(card_clocks_slow_start(&view(&[])).is_empty());
    }

    #[test]
    fn a_session_before_the_world_says_so() {
        let e = session(0, (0, 0), (0, 0), (0, 0));
        let v = card_clocks_slow_start(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("10 seconds read, none in the world (core 800 MHz of 2600"), "{}", v[0].title);
    }

    #[test]
    fn steady_clocks_are_info() {
        let e = session(100, (2450, 2490), (2460, 2490), (990, 980));
        let v = card_clocks_slow_start(&view(&e));
        assert_eq!(v[0].severity, Severity::Info, "{}", v[0].title);
        assert!(
            v[0].title.contains("core 2450 MHz (max 2600), memory 2490 MHz (max 2500); later 2460 MHz core, 2490 MHz memory (70 s)"),
            "{}",
            v[0].title
        );
        assert!(v[0].title.contains("other programs kept the 3D engine 1.0% busy"), "{}", v[0].title);
        assert!(v[0].cause.contains("held"), "{}", v[0].cause);
        assert_eq!(v[0].events.len(), 8);
    }

    #[test]
    fn a_low_memory_clock_at_the_start_is_flagged() {
        // The memory clock low for the whole session: under the max, not the later median.
        let e = session(100, (2450, 1600), (2460, 1600), (990, 985));
        let v = card_clocks_slow_start(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("SLOW START"), "{}", v[0].title);
        assert!(v[0].what.contains("memory 36% under the max") && !v[0].what.contains("under the later"), "{}", v[0].what);
    }

    #[test]
    fn a_core_clock_that_rises_later_is_flagged() {
        let e = session(100, (2100, 2490), (2450, 2490), (990, 985));
        let v = card_clocks_slow_start(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].what.contains("core 14% under the later median") && v[0].what.contains("core 19% under the max"), "{}", v[0].what);
    }

    #[test]
    fn a_short_session_has_no_later_median_but_the_max() {
        let e = session(35, (2450, 2490), (1000, 2490), (990, 985));
        let v = card_clocks_slow_start(&view(&e));
        assert_eq!(v[0].severity, Severity::Info, "{}", v[0].title);
        assert!(v[0].title.contains("no later median (only 5 s after the first 30 s)"), "{}", v[0].title);
    }

    #[test]
    fn other_programs_on_the_card_warn() {
        let e = session(100, (2450, 2490), (2460, 2490), (990, 800));
        let v = card_clocks_slow_start(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(!v[0].title.contains("SLOW START"), "{}", v[0].title);
        assert!(v[0].cause.contains("another program"), "{}", v[0].cause);
    }

    #[test]
    fn unread_shares_are_left_out() {
        let mut e = session(40, (2450, 2490), (2460, 2490), (0, 0));
        for x in &mut e {
            x.p[2] = pack_u16x4(0xFFFF, 0xFFFF, 0xFFFF, 0xFFFF);
        }
        let v = card_clocks_slow_start(&view(&e));
        assert!(!v[0].title.contains("other programs"), "{}", v[0].title);
    }
}
