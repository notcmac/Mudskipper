//! The speed lane (plan stage 8, lane speed-8a, 2026-12-18): where a frame's
//! time goes when it is not the card's.
//!
//! - [`present_waits`]: the line's thread waiting at presents for the card
//!   to run the present's list (`lane_speed_present_wait_us`, µs a frame) and the presents it
//!   let overlap the next frame (`lane_speed_present_overlapped`, `MUD_PRESENT_OVERLAP`). Without
//!   frame generation (native output) each present was waited for, and the
//!   present runs after the whole frame: card and line took turns (native
//!   1440p, play-1797621779: frame 25.5 ms median, card 17.1, the line 9-13
//!   ms a frame at presents).
//! - [`card_by_family`]: the card's time a frame by family while
//!   `MUD_SHADER_COSTS` measures it (`card_*_us`), G-buffer and post
//!   included.

use super::{Severity, Step, Verdict, View};
use crate::schema::{Col, FrameRec, flags};

/// The line's wait at presents a frame (mean, µs) worth a verdict.
pub const WAIT_WARN_US: u64 = 2_000;

fn game(f: &FrameRec) -> bool {
    f.get(Col::Flags) & (flags::LOADING | flags::GENERATED | flags::OUR_MENU) == 0 && f.get(Col::Draws) > 0
}

fn median(mut v: Vec<u64>) -> u64 {
    if v.is_empty() {
        return 0;
    }
    v.sort_unstable();
    v[v.len() / 2]
}

/// One verdict: the line waited at presents (a problem past
/// [`WAIT_WARN_US`] a frame with nothing overlapped), or what the overlap
/// left of it (info).
pub fn present_waits(view: &View<'_>) -> Vec<Verdict> {
    let frames: Vec<&FrameRec> = view.frames.iter().filter(|f| game(f)).collect();
    let (Some(first), Some(last)) = (frames.first(), frames.last()) else { return Vec::new() };
    let waited: u64 = frames.iter().map(|f| f.get(Col::SpeedPresentWaitUs)).sum();
    let overlapped: u64 = frames.iter().map(|f| f.get(Col::SpeedPresentOverlapped)).sum();
    if waited == 0 && overlapped == 0 {
        return Vec::new();
    }
    let n = frames.len() as u64;
    let mean_us = waited / n;
    let frame_med = median(frames.iter().map(|f| f.get(Col::FrameUs)).collect());
    let card_med = median(frames.iter().map(|f| f.get(Col::CardUs)).collect());
    let idle_med = frame_med.saturating_sub(card_med);
    let worst = frames.iter().max_by_key(|f| f.get(Col::SpeedPresentWaitUs)).copied().unwrap_or(first);
    let ms = |us: u64| us as f64 / 1000.0;
    let problem = mean_us >= WAIT_WARN_US && overlapped == 0;
    let mut v = Verdict::new(
        if problem { Severity::Problem } else { Severity::Info },
        if problem {
            format!("our line waited {:.1} ms a frame for the card at presents (card and line took turns)", ms(mean_us))
        } else {
            format!("presents overlapped the next frame {overlapped} times; the line waited {:.1} ms a frame at presents", ms(mean_us))
        },
    );
    v.what = format!(
        "Over {n} game frames: the line's thread waited {:.2} ms a frame for presents' lists (most {:.1} ms at frame {}); {overlapped} presents overlapped the next frame (MUD_PRESENT_OVERLAP); frame median {:.1} ms against card {:.1} ms ({:.1} ms a frame with the card not busy).",
        ms(mean_us),
        ms(worst.get(Col::SpeedPresentWaitUs)),
        worst.frame(),
        ms(frame_med),
        ms(card_med),
        ms(idle_med),
    );
    v.cause = if problem {
        "without frame generation each present of the title's picture is waited for until the card has run it, and it runs after the whole frame: the next frame's lists are sent only then".into()
    } else {
        "the presents' waits left (the one before each, or a read back on the processor)".into()
    };
    v.confidence = if problem { 0.8 } else { 0.9 };
    v.frames = (first.frame(), last.frame());
    v.us = (first.time_us(), last.time_us());
    v.steps.push(Step { us: worst.time_us(), frame: worst.frame(), text: format!("waited {:.1} ms at a present", ms(worst.get(Col::SpeedPresentWaitUs))) });
    if problem {
        v.next.push("Try MUD_PRESENT_OVERLAP=1 (the line waits for the present before, not this one; same picture)".into());
    }
    v.key = "speed:present_waits".into();
    vec![v]
}

/// The card's families with their columns, as the report names them.
const FAMILIES: [(&str, Col); 21] = [
    ("timed in all", Col::CardTimedUs),
    ("G-buffer", Col::CardGbufferUs),
    ("post", Col::CardPostUs),
    ("indirect light", Col::CardIndirectUs),
    ("final gather", Col::CardGatherUs),
    ("reflections", Col::CardReflectUs),
    ("traces", Col::CardTracesUs),
    // (Lane speed-8b: the rest of the title's passes, and what none names.)
    ("culling and depth", Col::SpeedCardCullUs),
    ("shadow maps", Col::SpeedCardShadowsUs),
    ("tiled lighting", Col::SpeedCardTiledUs),
    ("skinning", Col::SpeedCardSkinUs),
    ("effects", Col::SpeedCardEffectsUs),
    ("water", Col::SpeedCardWaterUs),
    ("sky and weather", Col::SpeedCardSkyUs),
    ("HUD", Col::SpeedCardHudUs),
    ("the title's copies", Col::SpeedCardCopiesUs),
    ("in no family (the log's \"card by pass\" line names them)", Col::SpeedCardRestUs),
    ("of it with no name", Col::SpeedCardUnnamedUs),
    ("RT builds", Col::CardRtBuildUs),
    ("ours", Col::CardOursUs),
    ("between lists", Col::CardBetweenListsUs),
];

/// One info verdict while the card's costs were measured: each family's
/// median ms a frame.
pub fn card_by_family(view: &View<'_>) -> Vec<Verdict> {
    let frames: Vec<&FrameRec> = view.frames.iter().filter(|f| game(f) && f.get(Col::CardTimedUs) > 0).collect();
    let (Some(first), Some(last)) = (frames.first(), frames.last()) else { return Vec::new() };
    let parts: Vec<String> = FAMILIES
        .iter()
        .map(|(name, c)| format!("{name} {:.2}", median(frames.iter().map(|f| f.get(*c)).collect()) as f64 / 1000.0))
        .collect();
    let card = median(frames.iter().map(|f| f.get(Col::CardUs)).collect()) as f64 / 1000.0;
    let mut v = Verdict::new(Severity::Info, format!("the card's time by family (median ms a frame, {} frames measured)", frames.len()));
    v.what = format!("Card busy {card:.2} ms; {}.", parts.join(", "));
    v.cause = "MUD_SHADER_COSTS was on (its timestamps cost the card a little)".into();
    v.confidence = 0.9;
    v.frames = (first.frame(), last.frame());
    v.us = (first.time_us(), last.time_us());
    v.key = "speed:card_by_family".into();
    let mut out = vec![v];
    out.extend(card_untimed(&frames, card));
    out
}

/// The card's busy time outside the title's timed commands (lane
/// speed-8b), split where the costs tell it, with the largest part as the
/// cause: the measuring's own timestamps, the title's lists called late
/// (the CPU side), or the change of list with the call in hand.
fn card_untimed(frames: &[&FrameRec], card: f64) -> Option<Verdict> {
    let (first, last) = (frames.first()?, frames.last()?);
    let m = |c: Col| median(frames.iter().map(|f| f.get(c)).collect()) as f64 / 1000.0;
    let timed = m(Col::CardTimedUs);
    let parts = [
        ("ours", m(Col::CardOursUs)),
        ("after the title's barriers", m(Col::SpeedGapBarriersUs)),
        ("after copies and clears", m(Col::SpeedGapCopiesUs)),
        ("at lists' ends", m(Col::SpeedGapListEndsUs)),
        ("other gaps in lists", m(Col::SpeedGapOtherUs)),
        ("lists called late: the title", m(Col::SpeedBetweenTitleUs)),
        ("lists called late: our line", m(Col::SpeedBetweenLineUs)),
        ("the change of list, the call in hand", m(Col::SpeedBetweenInHandUs)),
        ("the timestamps copied out (the measuring's own)", m(Col::SpeedBetweenStampsUs)),
    ];
    if parts.iter().all(|p| p.1 == 0.0) {
        return None;
    }
    let (top, top_ms) = parts.iter().fold(("", 0.0), |a, p| if p.1 > a.1 { (p.0, p.1) } else { a });
    let text: Vec<String> = parts.iter().map(|(n, ms)| format!("{n} {ms:.2}")).collect();
    let mut v = Verdict::new(
        Severity::Info,
        format!("the card's time outside the title's commands: {:.2} ms a frame, most {top}", (card - timed).max(0.0)),
    );
    v.what = format!("Card busy {card:.2} ms, the title's commands {timed:.2}; medians: {}.", text.join(", "));
    v.cause = format!(
        "{top} ({top_ms:.2} ms): {}",
        match top {
            t if t.starts_with("the timestamps") => "MUD_SHADER_COSTS's own cost; the card is faster than measured",
            t if t.starts_with("lists called late") => "the card waited for the CPU side (the title or our line), not for its work",
            t if t.starts_with("the change") => "list changes on the card: fewer, larger submissions would save it",
            t if t.starts_with("ours") => "our own passes (uploads, compares, the upscaler)",
            _ => "waits inside the title's lists",
        }
    );
    v.confidence = 0.7;
    v.frames = (first.frame(), last.frame());
    v.us = (first.time_us(), last.time_us());
    v.key = "speed:card_untimed".into();
    Some(v)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;
    use crate::schema::EventRec;

    fn view<'a>(f: &'a [FrameRec], e: &'a [EventRec]) -> View<'a> {
        View { frames: f, events: e, history: &[], source: Source::None, online: false }
    }

    fn frames(n: u64, waited: u64, overlapped: u64) -> Vec<FrameRec> {
        (0..n)
            .map(|i| {
                let mut f = FrameRec::ZERO;
                f.set(Col::Frame, i);
                f.set(Col::TimeUs, i * 25_000);
                f.set(Col::FrameUs, 25_000);
                f.set(Col::CardUs, 17_000);
                f.set(Col::Draws, 4500);
                f.set(Col::SpeedPresentWaitUs, waited);
                f.set(Col::SpeedPresentOverlapped, overlapped);
                f
            })
            .collect()
    }

    #[test]
    fn nothing_without_waits() {
        assert!(present_waits(&view(&frames(10, 0, 0), &[])).is_empty());
    }

    #[test]
    fn long_waits_without_overlap_are_a_problem_naming_the_switch() {
        let f = frames(100, 10_000, 0);
        let v = present_waits(&view(&f, &[]));
        assert_eq!((v.len(), v[0].severity), (1, Severity::Problem));
        assert!(v[0].title.contains("10.0 ms"), "{}", v[0].title);
        assert!(v[0].what.contains("8.0 ms a frame with the card not busy"), "{}", v[0].what);
        assert!(v[0].next[0].contains("MUD_PRESENT_OVERLAP=1"));
    }

    #[test]
    fn overlapped_presents_are_info() {
        let f = frames(100, 300, 1);
        let v = present_waits(&view(&f, &[]));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("100 times"), "{}", v[0].title);
        assert!(v[0].next.is_empty());
    }

    #[test]
    fn families_only_while_measured() {
        let mut f = frames(10, 0, 0);
        assert!(card_by_family(&view(&f, &[])).is_empty());
        for r in &mut f {
            r.set(Col::CardTimedUs, 15_000);
            r.set(Col::CardGbufferUs, 4_200);
            r.set(Col::CardPostUs, 1_100);
        }
        let v = card_by_family(&view(&f, &[]));
        assert!(v[0].what.contains("G-buffer 4.20") && v[0].what.contains("post 1.10"), "{}", v[0].what);
        assert_eq!(v.len(), 1, "no untimed split without its columns");
    }

    /// Lane speed-8b: the untimed time split, its largest part the cause.
    #[test]
    fn the_untimed_time_names_its_largest_part() {
        let mut f = frames(10, 0, 0);
        for r in &mut f {
            r.set(Col::CardTimedUs, 12_000);
            r.set(Col::SpeedCardShadowsUs, 2_000);
            r.set(Col::SpeedBetweenStampsUs, 2_500);
            r.set(Col::SpeedBetweenTitleUs, 900);
        }
        let v = card_by_family(&view(&f, &[]));
        assert!(v[0].what.contains("shadow maps 2.00"), "{}", v[0].what);
        assert_eq!(v.len(), 2);
        assert!(v[1].title.contains("5.00 ms a frame, most the timestamps"), "{}", v[1].title);
        assert!(v[1].cause.contains("the card is faster than measured"), "{}", v[1].cause);
    }
}
