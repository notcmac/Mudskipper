//! Host ray tracing's structure memory against its live structures (memory
//! lane, plan stage 4a P3, 2026-12-18): `lane_mem_slab_ratio_pct` (structure
//! memory over live structures plus work buffers, %) and
//! `lane_mem_slab_slack` (bytes), with the waste press's events (code
//! [`EVENT_WASTE`], aux 1 on, 0 off). The stage's aim: at most 1.3x.

use super::{Severity, Step, Verdict, View};
use crate::schema::{Col, FrameRec, flags};

/// The waste press's event code (the memory lane's reserved codes).
pub const EVENT_WASTE: u16 = 150;
/// The aim: structure memory at most this % of live plus work.
pub const AIM_PCT: u64 = 130;
/// Over the aim this long (game time, µs) is a warning.
pub const OVER_WARN_US: u64 = 10_000_000;

fn game(f: &FrameRec) -> bool {
    f.get(Col::Flags) & (flags::LOADING | flags::GENERATED | flags::OUR_MENU) == 0 && f.get(Col::MemSlabRatioPct) > 0
}

/// One verdict over the frames with a ratio: over the aim for 10 s or more
/// a warning, else an info line (the A/B's number either way).
pub fn slab_ratio(view: &View<'_>) -> Vec<Verdict> {
    let frames: Vec<&FrameRec> = view.frames.iter().filter(|f| game(f)).collect();
    let (Some(first), Some(last)) = (frames.first(), frames.last()) else { return Vec::new() };
    let mut ratios: Vec<u64> = frames.iter().map(|f| f.get(Col::MemSlabRatioPct)).collect();
    ratios.sort_unstable();
    let median = ratios[ratios.len() / 2];
    let peak = frames.iter().max_by_key(|f| f.get(Col::MemSlabRatioPct)).copied().unwrap_or(first);
    let slack_peak = frames.iter().map(|f| f.get(Col::MemSlabSlack)).max().unwrap_or(0);
    let over: Vec<&&FrameRec> = frames.iter().filter(|f| f.get(Col::MemSlabRatioPct) > AIM_PCT).collect();
    let over_us: u64 = over.iter().map(|f| f.get(Col::FrameUs)).sum();
    let total_us: u64 = frames.iter().map(|f| f.get(Col::FrameUs)).sum();
    let presses: Vec<_> = view.events.iter().filter(|e| e.kind == EVENT_WASTE && e.aux & 1 == 1).collect();
    let warn = over_us >= OVER_WARN_US;
    let x = |pct: u64| pct as f64 / 100.0;
    let mut v = Verdict::new(
        if warn { Severity::Warning } else { Severity::Info },
        if warn {
            format!("RT structure memory over 1.3x its live structures for {:.0} s (peak {:.2}x)", over_us as f64 / 1e6, x(peak.get(Col::MemSlabRatioPct)))
        } else {
            format!("RT structure memory within 1.3x of its live structures (median {:.2}x)", x(median))
        },
    );
    v.what = format!(
        "Structure memory over live structures plus work: median {:.2}x, peak {:.2}x at frame {}; slack up to {} MB; over {:.2}x for {:.1} of {:.1} s; the waste press began {} times.",
        x(median),
        x(peak.get(Col::MemSlabRatioPct)),
        peak.frame(),
        slack_peak >> 20,
        x(AIM_PCT),
        over_us as f64 / 1e6,
        total_us as f64 / 1e6,
        presses.len()
    );
    v.cause = if !warn {
        "the slabs' moves keep up with structures that end".into()
    } else if presses.is_empty() {
        "slabs left part-empty as structures end; the moves press only near the budget (MUD_RT_SLAB_PRESS at 85 %)".into()
    } else {
        "the waste press ran but the slack stayed: it may lie outside the shared slabs (positions pool, title blocks, own slabs)".into()
    };
    v.confidence = if warn { 0.7 } else { 0.9 };
    v.frames = (first.frame(), last.frame());
    v.us = (first.time_us(), last.time_us());
    v.events = presses.iter().map(|e| e.id).collect();
    v.steps.push(Step {
        us: peak.time_us(),
        frame: peak.frame(),
        text: format!("peak {:.2}x, slack {} MB", x(peak.get(Col::MemSlabRatioPct)), peak.get(Col::MemSlabSlack) >> 20),
    });
    for e in presses.iter().take(4) {
        v.steps.push(Step { us: e.us, frame: u64::from(e.frame), text: format!("waste press on at {:.2}x", x(e.p[0])) });
    }
    if warn {
        let on = view.switch("MUD_RT_SLAB_PRESS_WASTE").is_some_and(|s| !crate::says_off(&s));
        v.next.push(if on {
            "Read the memory fixes' line (slabs free vs slack) to see where the slack lies".into()
        } else {
            "Try MUD_RT_SLAB_PRESS_WASTE=1 (press the slabs' moves by waste, not only near the budget)".into()
        });
    }
    v.key = "memory:rt_slab_ratio".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;
    use crate::schema::EventRec;

    fn view<'a>(f: &'a [FrameRec], e: &'a [EventRec]) -> View<'a> {
        View { frames: f, events: e, history: &[], source: Source::None, online: false }
    }

    fn frames(n: u64, pct: u64) -> Vec<FrameRec> {
        (0..n)
            .map(|i| {
                let mut f = FrameRec::ZERO;
                f.set(Col::Frame, i);
                f.set(Col::TimeUs, i * 100_000);
                f.set(Col::FrameUs, 100_000);
                f.set(Col::MemSlabRatioPct, pct);
                f.set(Col::MemSlabSlack, 700 << 20);
                f
            })
            .collect()
    }

    #[test]
    fn nothing_without_the_column() {
        assert!(slab_ratio(&view(&frames(10, 0), &[])).is_empty());
    }

    #[test]
    fn over_the_aim_for_ten_seconds_warns_and_names_the_switch() {
        let f = frames(150, 200);
        let v = slab_ratio(&view(&f, &[]));
        assert_eq!((v.len(), v[0].severity), (1, Severity::Warning));
        assert!(v[0].title.contains("for 15 s") && v[0].title.contains("2.00x"), "{}", v[0].title);
        assert!(v[0].what.contains("slack up to 700 MB") && v[0].what.contains("began 0 times"), "{}", v[0].what);
        assert!(v[0].next[0].contains("MUD_RT_SLAB_PRESS_WASTE=1"));
    }

    #[test]
    fn within_the_aim_is_info_and_counts_presses() {
        let mut f = frames(150, 120);
        f[3].set(Col::MemSlabRatioPct, 140);
        let e = EventRec { id: 7, us: 300_000, frame: 3, kind: EVENT_WASTE, aux: 1, text: 0, thread: 1, p: [140, 0, 0, 0] };
        let off = EventRec { id: 8, aux: 0, ..e };
        let v = slab_ratio(&view(&f, &[e, off]));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("median 1.20x"), "{}", v[0].title);
        assert_eq!(v[0].events, vec![7]);
        assert!(v[0].what.contains("began 1 times"), "{}", v[0].what);
    }
}
