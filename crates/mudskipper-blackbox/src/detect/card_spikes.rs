//! Lane rw-lows-card (2026-12-21): the frames whose card time spiked, what
//! was beside them (our menu open, new memory, the title's frames lumped),
//! the lows without our menu's frames (`card_spikes`); the spikes' passes
//! against the usual while the card was timed (`card_spike_passes`, event
//! 401). The menus' pictures are lane rw-lows-worst's `menu_repaint` (event
//! 406, `MUD_MENU_PARTIAL`).
//!
//! Why: drive 10 of 2026-12-21 had 81 hitches the card caused; 49 of them
//! (and 57 of its 93 frames of 80 ms or more) came in the 17 s the F1 menu
//! was open, one every 0.3 s, each a 33 MB picture sent up through a new
//! upload buffer. Its 1% and 0.1% lows (12.1 and 7.5 fps by the mean of the
//! worst frames) were 14.5 and 8.5 without those frames. A drive's lows
//! should be read without our own menu, and its spikes by what was beside
//! them.

use super::{Severity, Verdict, View};
use crate::payload::unpack_u32x2;
use crate::schema::{Col, EventKind, EventRec, FrameRec, flags};

/// A spike's card time at least (as the GPU crate's `spikes::SPIKE_US`).
pub const SPIKE_US: u64 = 40_000;
/// And at least this many times the usual (a running mean of the frames
/// before that were none).
pub const SPIKE_TIMES: f64 = 2.0;
/// The usual's weight of a new frame.
const USUAL_ALPHA: f64 = 0.05;
/// The share of spikes with our menu open from which the verdict warns.
pub const MENU_WARN_SHARE: f64 = 0.25;
/// New memory made resident in a spike's frame (µs) from which it counts.
pub const NEW_MEMORY_US: u64 = 5_000;

/// Whether the frame counts toward the rates and lows: not a loading or
/// UI-only screen, not generated, with a time.
fn counted(f: &FrameRec) -> bool {
    f.get(Col::Flags) & (flags::LOADING | flags::GENERATED) == 0 && f.get(Col::FrameUs) > 0
}

/// The indices of the spikes among `frames` (in time order). Pure.
pub fn find(frames: &[FrameRec]) -> Vec<usize> {
    let mut usual = 0.0f64;
    let mut out = Vec::new();
    for (i, f) in frames.iter().enumerate() {
        if !counted(f) {
            continue;
        }
        let card = f.get(Col::CardUs);
        if usual > 0.0 && card >= SPIKE_US && card as f64 >= SPIKE_TIMES * usual {
            out.push(i);
        } else if card > 0 {
            usual = if usual > 0.0 {
                usual + (card as f64 - usual) * USUAL_ALPHA
            } else {
                card as f64
            };
        }
    }
    out
}

/// The 1% and 0.1% lows (fps at the 99th and 99.9th percentile frame time)
/// of the counted frames, those with our menu open left out if `no_menu`.
/// Pure.
pub fn lows(frames: &[FrameRec], no_menu: bool) -> (f64, f64, usize) {
    let mut t: Vec<u64> = frames
        .iter()
        .filter(|f| counted(f) && !(no_menu && f.get(Col::Flags) & flags::OUR_MENU != 0))
        .map(|f| f.get(Col::FrameUs))
        .collect();
    if t.is_empty() {
        return (0.0, 0.0, 0);
    }
    t.sort_unstable();
    let at = |q: f64| t[((t.len() - 1) as f64 * q).round() as usize];
    let fps = |us: u64| if us == 0 { 0.0 } else { 1e6 / us as f64 };
    (fps(at(0.99)), fps(at(0.999)), t.len())
}

/// One verdict where the card spiked: how many in the game's frames, with
/// new memory, with the title's frames lumped; the spikes while our menu was
/// open counted apart and left out (lane m-report, 2026-12-22: 86 of drive
/// 26's 96 spikes came with the F1 menu open, and the verdict read them as
/// the drive's); the lows with and without our menu.
pub fn card_spikes(view: &View<'_>) -> Vec<Verdict> {
    let all = find(view.frames);
    if all.is_empty() {
        return Vec::new();
    }
    let in_menu = |i: &usize| view.frames[*i].get(Col::Flags) & flags::OUR_MENU != 0;
    let menu = all.iter().filter(|i| in_menu(i)).count();
    let spikes: Vec<usize> = all.iter().copied().filter(|i| !in_menu(i)).collect();
    let events: Vec<&EventRec> = view.events_of(EventKind::CardSpike).collect();
    let by_frame = |frame: u64| {
        events
            .iter()
            .find(|e| u64::from(e.frame) == frame || u64::from(e.frame) == frame + 1)
    };
    let (mut memory, mut lumped, mut overlay_kib) = (0usize, 0usize, 0u64);
    let mut worst = (0u64, 0u64);
    for &i in &spikes {
        let f = &view.frames[i];
        if f.get(Col::CpuC1) >= 2 {
            lumped += 1;
        }
        if let Some(e) = by_frame(f.frame()) {
            if unpack_u32x2(e.p[2])[1] >= NEW_MEMORY_US {
                memory += 1;
            }
            overlay_kib += unpack_u32x2(e.p[3])[1];
        }
        if f.get(Col::CardUs) > worst.0 {
            worst = (f.get(Col::CardUs), f.frame());
        }
    }
    let n = spikes.len();
    let share = menu as f64 / all.len() as f64;
    let menu_text = if menu > 0 { format!("; {menu} more while our menu was open, left out") } else { String::new() };
    // (Lane fx-card, the integration review's finding 4: what grew is said
    // only as measured: by card_spike_passes' own sums while the card was
    // timed, and not at all in a run that was not.)
    let grew = match spike_growth(view) {
        None => "what grew is not known: the card was not timed in them (MUD_CARD_TIMING=1, then card_spike_passes)",
        Some((title, outside)) if title_grew(title, outside) => "the title's card work grew in them (see card_spike_passes)",
        Some(_) => "the growth is mostly outside the title's lists, not its card work (see card_spike_passes)",
    };
    let mut v = Verdict::new(
        Severity::Info,
        // (Lane m-card, M2-2, 2026-12-22: not "card spikes": the card time
        // of these frames grows outside the title's lists, waits and the
        // queue running dry, not the title's passes; card_spike_passes and
        // card_outside name it. Lane m-report: the menu's frames apart.)
        if n == 0 {
            format!(
                "{menu} long card frames (40 ms or more of card time, twice the usual), all while our menu was open: \
                 none in the game's frames"
            )
        } else {
            format!(
                "{n} long card frames (40 ms or more of card time, twice the usual) in the game's frames: {memory} with new \
                 memory made resident, {lumped} over two or more of the title's frames{menu_text}; {grew}"
            )
        },
    );
    let (low1, low01, counted) = lows(view.frames, false);
    let (low1_no, low01_no, kept) = lows(view.frames, true);
    v.what = format!(
        "the longest {:.1} ms of card in the game's frames (frame {}); the overlay sent up {overlay_kib} KiB in those spikes' \
         frames; lows without the {} frames our menu was open (the report's): 1% {low1_no:.1} fps, 0.1% {low01_no:.1} fps; \
         with them, over {counted} frames: 1% {low1:.1}, 0.1% {low01:.1}",
        worst.0 as f64 / 1000.0,
        worst.1,
        counted - kept,
    );
    // (Lane rw-lines2, 2026-12-21: with MUD_MENU_PARTIAL on the picture goes
    // as its changed rectangle; the spikes while the menu is open are then
    // what the title drew meanwhile, its map or a teleport's streaming, not
    // our picture: drive 13 sent 1 picture whole, the menu's first, and 69
    // rectangles of 0.4 MB on average.)
    let partial = events.iter().any(|e| unpack_u32x2(e.p[3])[0] & 2 != 0);
    let menu_many = all.len() >= 5 && share >= MENU_WARN_SHARE;
    v.cause = if menu_many && partial {
        "spikes with our menu open (left out): with MUD_MENU_PARTIAL on, what the title drew meanwhile (its own screens, \
         such as the map, or a teleport's streaming), not our picture; in the game's frames: new memory is the paging \
         queue's wait, lumped is several of the title's frames in one of ours"
            .into()
    } else if menu_many {
        "spikes with our menu open (left out): its picture sent up whole when it changes (33 MB at 4K) through a new upload \
         buffer; in the game's frames: new memory is the paging queue's wait, lumped is several of the title's frames in one \
         of ours"
            .into()
    } else {
        "spikes with new memory: the paging queue's wait (streaming bursts); lumped: the card ran several of the title's \
         frames in one of ours; the rest: the passes (event card_spike_pass, with MUD_CARD_TIMING=1)"
            .into()
    };
    v.confidence = 0.6;
    let shown = if spikes.is_empty() { &all } else { &spikes };
    let (a, b) = (&view.frames[shown[0]], &view.frames[shown[shown.len() - 1]]);
    v.frames = (a.frame(), b.frame());
    v.us = (a.get(Col::TimeUs), b.get(Col::TimeUs));
    if menu > 0 {
        v.next.push("drives: keep the F1 menu shut while driving (its frames are left out of the numbers)".into());
        v.next.push("MUD_MENU_PARTIAL=1 (the menus' pictures by their changed rectangle, through the upload pool)".into());
    }
    v.next.push("the passes of the spikes: MUD_CARD_TIMING=1 (cheap), then the verdict card_spike_passes".into());
    v.key = "speed:card_spikes".into();
    vec![v]
}

/// Whether a category of `card_spike_pass` is time outside the title's
/// lists (the GPU crate's spikes: "outside lists: ...", and before lane
/// m-card "outside lists (waits, the paging fence)"). Pure.
pub fn outside_name(name: &str) -> bool {
    name.starts_with("outside lists")
}

/// The spikes' card time by category while the card was timed (event 401,
/// those while our menu was open left out, and those of a frame the lows
/// toolkit forced a pass dump for that was no spike: event 674 with `kinds`
/// bit 1, design D04): each category's µs in the
/// spikes and its usual, the most above its usual first; the spikes'
/// frames; the events.
#[allow(clippy::type_complexity)]
fn spike_sums<'a>(view: &View<'a>) -> (Vec<(String, u64, u64)>, Vec<u64>, Vec<&'a EventRec>) {
    let menu: std::collections::HashSet<u64> =
        view.frames.iter().filter(|f| f.get(Col::Flags) & flags::OUR_MENU != 0).map(|f| f.frame()).collect();
    let forced = forced_frames(view);
    let events: Vec<&EventRec> =
        view.events_of(EventKind::CardSpikePass).filter(|e| !menu.contains(&e.p[3]) && !forced.contains(&e.p[3])).collect();
    let mut by: Vec<(String, u64, u64)> = Vec::new();
    let mut spikes: Vec<u64> = Vec::new();
    for e in &events {
        let name = view
            .string(e.text_id())
            .unwrap_or("(name not kept)")
            .to_owned();
        if !spikes.contains(&e.p[3]) {
            spikes.push(e.p[3]);
        }
        match by.iter_mut().find(|b| b.0 == name) {
            Some(b) => {
                b.1 += e.p[0];
                b.2 += e.p[1];
            }
            None => by.push((name, e.p[0], e.p[1])),
        }
    }
    by.sort_by(|a, b| {
        (b.1.saturating_sub(b.2))
            .cmp(&a.1.saturating_sub(a.2))
            .then_with(|| a.0.cmp(&b.0))
    });
    (by, spikes, events)
}

/// The frames the lows toolkit forced a pass dump for (event 674, `kinds`
/// bit 1) that were no card spike (no event 400 for that frame): their 401
/// rows belong to the toolkit's captures, not to the spikes (design D04).
fn forced_frames(view: &View<'_>) -> std::collections::HashSet<u64> {
    let spikes: std::collections::HashSet<u64> = view.events_of(EventKind::CardSpike).map(|e| u64::from(e.frame)).collect();
    view.events_of(EventKind::SlowCapture)
        .filter(|e| e.p[3] & 1 != 0 && !spikes.contains(&e.p[0]))
        .map(|e| e.p[0])
        .collect()
}

/// The growth over the usual, ms a spike, of the title's passes and of the
/// time outside its lists (lane m-card, M2-2), from `by` over `n` spikes.
/// Pure.
fn growth_of(by: &[(String, u64, u64)], n: f64) -> (f64, f64) {
    let ms = |us: u64| us as f64 / 1000.0 / n;
    let growth = |pick: &dyn Fn(&str) -> bool| -> f64 {
        by.iter().filter(|b| pick(&b.0)).map(|b| ms(b.1) - ms(b.2)).sum::<f64>() + 0.0
    };
    let outside = growth(&|n: &str| outside_name(n));
    let title = growth(&|n: &str| !outside_name(n) && !matches!(n, "ours" | "untimed in lists (barriers, copies, clears)"));
    (title, outside)
}

/// Whether a long frame is the title's card work: its passes grew by more
/// than the time outside its lists, and by a millisecond at least. Pure.
fn title_grew(title: f64, outside: f64) -> bool {
    title >= outside.max(1.0)
}

/// [`growth_of`] of the view's spikes; `None` when none was timed.
fn spike_growth(view: &View<'_>) -> Option<(f64, f64)> {
    let (by, spikes, _) = spike_sums(view);
    (!spikes.is_empty()).then(|| growth_of(&by, spikes.len() as f64))
}

/// One verdict while the card was timed: the categories whose time in the
/// spikes' frames rose most over their usual, summed over every spike.
pub fn card_spike_passes(view: &View<'_>) -> Vec<Verdict> {
    // (Lane m-report: the spikes while our menu was open left out.)
    let (by, spikes, events) = spike_sums(view);
    if events.is_empty() {
        return Vec::new();
    }
    let n = spikes.len().max(1) as f64;
    let ms = |us: u64| us as f64 / 1000.0 / n;
    let top: Vec<String> = by
        .iter()
        .take(3)
        .map(|(name, now, was)| format!("{name} +{:.1} ms", ms(now.saturating_sub(*was))))
        .collect();
    // (Lane m-card, M2-2: the growth of the title's passes against the
    // time outside its lists, so a long frame is called the title's card
    // work only when its passes grew.)
    let (title, outside) = growth_of(&by, n);
    let whose = if title_grew(title, outside) {
        "the title's card work grew"
    } else {
        "not the title's card work: the growth is outside its lists"
    };
    let mut v = Verdict::new(
        Severity::Info,
        format!(
            "long card frames by pass and cause, {whose} (its passes {title:+.1} ms a frame, outside its lists {outside:+.1}); \
             the most above the usual: {}",
            top.join(", ")
        ),
    );
    let all: Vec<String> = by
        .iter()
        .map(|(name, now, was)| format!("{name} {:.1} ms (usual {:.1})", ms(*now), ms(*was)))
        .collect();
    v.what = format!(
        "over {} spikes, a spike's mean by category: {}",
        spikes.len(),
        all.join(", ")
    );
    v.cause = "a pass far over its usual: its cost jumped (shader first use, the title's heavier frames, ray tracing's builds); \
               outside lists, by cause: the list in hand at the paging fence (new memory) or a queue wait of ours, the queue \
               empty because the title or our line called late, or the list boundaries (card_outside has the steady split)"
        .into();
    v.confidence = 0.5;
    if let (Some(a), Some(b)) = (events.first(), events.last()) {
        v.frames = (u64::from(a.frame), u64::from(b.frame));
        v.us = (a.us, b.us);
    }
    v.key = "speed:card_spike_passes".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;
    use crate::payload::pack_u32x2;

    fn frame(n: u64, card_ms: u64, menu: bool, presents: u64) -> FrameRec {
        let mut f = FrameRec::ZERO;
        f.set(Col::Frame, n);
        f.set(Col::TimeUs, n * 22_000);
        f.set(Col::FrameUs, (card_ms + 1) * 1000);
        f.set(Col::CardUs, card_ms * 1000);
        f.set(Col::CpuC1, presents);
        if menu {
            f.set(Col::Flags, flags::OUR_MENU);
        }
        f
    }

    fn ev(kind: EventKind, frame: u32, p: [u64; 4]) -> EventRec {
        EventRec {
            id: u64::from(frame),
            us: u64::from(frame) * 22_000,
            frame,
            kind: kind as u16,
            p,
            ..Default::default()
        }
    }

    fn view<'a>(frames: &'a [FrameRec], events: &'a [EventRec]) -> View<'a> {
        View {
            frames,
            events,
            history: &[],
            source: Source::None,
            online: false,
        }
    }

    #[test]
    fn spikes_are_long_and_twice_the_usual() {
        let mut frames: Vec<FrameRec> = (1..=300).map(|n| frame(n, 22, false, 1)).collect();
        frames[100] = frame(101, 100, true, 2);
        frames[150] = frame(151, 45, false, 1);
        frames[200] = frame(201, 38, false, 1);
        assert_eq!(find(&frames), vec![100, 150], "38 ms is under 40");
        let mut loading = frames.clone();
        loading[100].set(Col::Flags, flags::LOADING);
        assert_eq!(find(&loading), vec![150]);
    }

    #[test]
    fn the_verdict_tells_the_menu_and_the_lows_without_it() {
        let mut frames: Vec<FrameRec> = (1..=1000).map(|n| frame(n, 20, false, 1)).collect();
        for k in 0..6 {
            frames[100 + k * 20] = frame(101 + k as u64 * 20, 110, true, 2);
        }
        frames[700] = frame(701, 60, false, 2);
        let e = [
            ev(
                EventKind::CardSpike,
                101,
                [
                    110_000,
                    111_000,
                    pack_u32x2(1, 12_000),
                    pack_u32x2(1, 32_400),
                ],
            ),
            ev(
                EventKind::CardSpike,
                701,
                [60_000, 61_000, pack_u32x2(1, 9_000), pack_u32x2(0, 500)],
            ),
        ];
        let v = card_spikes(&view(&frames, &e));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Info, "{}", v[0].title);
        assert!(v[0].title.starts_with("1 long card frames"), "{}", v[0].title);
        assert!(
            v[0].title
                .contains("in the game's frames: 1 with new memory"),
            "{}",
            v[0].title
        );
        assert!(v[0].title.contains("1 over two or more of the title's frames; 6 more while our menu was open, left out"), "{}", v[0].title);
        // (Lane fx-card: no pass events, so what grew is not claimed.)
        assert!(v[0].title.ends_with("what grew is not known: the card was not timed in them (MUD_CARD_TIMING=1, then card_spike_passes)"), "{}", v[0].title);
        // Timed, the title's passes grew: said so, as card_spike_passes says.
        let mut timed = e.to_vec();
        timed.push(ev(EventKind::CardSpikePass, 701, [30_000, 2_000, 60_000, 701]));
        let v = card_spikes(&view(&frames, &timed));
        assert!(v[0].title.ends_with("the title's card work grew in them (see card_spike_passes)"), "{}", v[0].title);
        assert!(card_spike_passes(&view(&frames, &timed))[0].title.contains("the title's card work grew"));
        // A pass event of a spike while our menu was open does not count.
        let mut menus = e.to_vec();
        menus.push(ev(EventKind::CardSpikePass, 101, [30_000, 2_000, 110_000, 101]));
        assert!(card_spikes(&view(&frames, &menus))[0].title.contains("what grew is not known"));
        assert!(v[0].what.contains("500 KiB"), "{}", v[0].what);
        let (low1, _, _) = lows(&frames, false);
        let (low1_no, _, kept) = lows(&frames, true);
        assert_eq!(kept, 994);
        assert!(
            low1_no > low1 || (low1_no - low1).abs() < 1e-9,
            "{low1} {low1_no}"
        );
        let none: Vec<FrameRec> = (1..=100).map(|n| frame(n, 20, false, 1)).collect();
        assert!(card_spikes(&view(&none, &[])).is_empty());
    }

    #[test]
    fn passes_are_summed_over_spikes_most_above_first() {
        let mut e = vec![
            ev(EventKind::CardSpikePass, 10, [30_000, 2_000, 100_000, 10]),
            ev(EventKind::CardSpikePass, 10, [5_000, 4_000, 100_000, 10]),
            ev(EventKind::CardSpikePass, 50, [10_000, 2_000, 60_000, 50]),
        ];
        // (No strings kept in the test's view: every name reads the same.)
        let v = card_spike_passes(&view(&[], &e));
        assert_eq!(v.len(), 1);
        assert!(v[0].what.starts_with("over 2 spikes"), "{}", v[0].what);
        // (Lane m-card: no name says "outside lists" here, so all of the
        // growth is the passes'.)
        assert!(v[0].title.contains("the title's card work grew (its passes +18.5 ms a frame, outside its lists +0.0)"), "{}", v[0].title);
        assert!(outside_name("outside lists: list in hand, new memory made resident (paging fence)"));
        assert!(outside_name("outside lists (waits, the paging fence)"), "older recordings");
        assert!(!outside_name("G-buffer"));
        e.clear();
        assert!(card_spike_passes(&view(&[], &e)).is_empty());
    }

    /// Design D04 test 19b: the 401 rows of a frame the lows toolkit forced
    /// (event 674, kinds bit 1) are left out; a real spike's stay.
    #[test]
    fn forced_capture_rows_are_left_out() {
        let mut e = vec![
            ev(EventKind::CardSpikePass, 10, [30_000, 2_000, 100_000, 10]),
            ev(EventKind::CardSpikePass, 50, [10_000, 2_000, 25_000, 50]),
            ev(EventKind::SlowCapture, 50, [50, 26_000, 25_000, 1]),
        ];
        e.sort_by_key(|x| x.us);
        let v = card_spike_passes(&view(&[], &e));
        assert!(v[0].what.starts_with("over 1 spike"), "{}", v[0].what);
        // Kinds without bit 1 (no pass dump forced): the rows count.
        e[2].p[3] = 2;
        let v = card_spike_passes(&view(&[], &e));
        assert!(v[0].what.starts_with("over 2 spikes"), "{}", v[0].what);
        // A forced frame that was a real spike too (event 400): the rows count.
        e[2].p[3] = 1;
        e.push(ev(EventKind::CardSpike, 50, [45_000, 46_000, 0, 0]));
        let v = card_spike_passes(&view(&[], &e));
        assert!(v[0].what.starts_with("over 2 spikes"), "{}", v[0].what);
        // Only forced rows: no verdict.
        let only = [ev(EventKind::CardSpikePass, 50, [10_000, 2_000, 25_000, 50]), ev(EventKind::SlowCapture, 50, [50, 26_000, 25_000, 1])];
        assert!(card_spike_passes(&view(&[], &only)).is_empty());
    }
}
