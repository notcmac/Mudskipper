//! The CPU lane's fourth part (plan stage 7, lane cpu-7d, 2026-12-19): heavy
//! lists translated on the fast cores before their submit
//! (`MUD_THIN_HEAVY_FAST`).
//!
//! Event 185 (the GPU crate's `blackbox::cpu_7d`) comes on each frame where
//! a translator took a list as submitted before the title submitted it:
//! `[by_draws, by_title_list, stretch_us, slow_us]`. [`heavy_fast`] says how
//! many lists and how much of their time, and whether the placement took:
//! a stretch begun or ended on a slow core counts as slow, so most of the
//! time there means the fast cores were full (the title's own threads) and
//! the switch did little.

use super::{Severity, Verdict, View};

/// Event 185: `[by_draws, by_title_list, stretch_us, slow_us]`.
pub const EVENT_HEAVY_FAST: u16 = 185;
/// Of the placed stretches' time, this share or more on the slow cores: the
/// placement did not take.
pub const SLOW_SHARE: f64 = 0.5;

/// Heavy lists placed as submitted ones: how many, their time, and what of
/// it still ran on the slow cores.
pub fn heavy_fast(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<_> = view
        .events
        .iter()
        .filter(|e| e.kind == EVENT_HEAVY_FAST)
        .collect();
    if events.is_empty() {
        return Vec::new();
    }
    let sum = |i: usize| events.iter().map(|e| e.p[i]).sum::<u64>();
    let (by_draws, by_title, us, slow) = (sum(0), sum(1), sum(2), sum(3));
    let share = if us > 0 { slow as f64 / us as f64 } else { 0.0 };
    let frames = events.len();
    let mut v = if share >= SLOW_SHARE {
        let mut v = Verdict::new(
            Severity::Warning,
            format!(
                "heavy lists placed on the fast cores before their submit still ran {:.0}% on the slow cores",
                share * 100.0
            ),
        );
        v.cause = "the fast cores were busy with the title's own threads; the system kept our translators where there was room".into();
        v.next.push("A/B MUD_TITLE_SLOW_CORES with MUD_THIN_HEAVY_FAST on: the title's job workers on the slow cores leave the fast ones".into());
        v.confidence = 0.5;
        v
    } else {
        let mut v = Verdict::new(
            Severity::Info,
            format!(
                "{} heavy lists translated as submitted before their submit, {:.0}% of it on the slow cores",
                by_draws + by_title,
                share * 100.0
            ),
        );
        v.cause = "MUD_THIN_HEAVY_FAST: the translators of the frame's heaviest lists ran on the fast cores".into();
        v.confidence = 0.6;
        v
    };
    v.what = format!(
        "Over {frames} frames: {by_draws} lists placed by their draws, {by_title} by their title list (foreseen); \
         {:.1} ms translated so in all, {:.1} ms of it in stretches begun or ended on a slow core.",
        us as f64 / 1e3,
        slow as f64 / 1e3
    );
    if let (Some(a), Some(b)) = (events.first(), events.last()) {
        v.frames = (u64::from(a.frame), u64::from(b.frame));
        v.us = (a.us, b.us);
    }
    v.events = events.iter().take(8).map(|e| e.id).collect();
    v.key = "heavy_fast".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;
    use crate::schema::{EventRec, FrameRec};

    fn view<'a>(f: &'a [FrameRec], e: &'a [EventRec]) -> View<'a> {
        View {
            frames: f,
            events: e,
            history: &[],
            source: Source::None,
            online: false,
        }
    }

    fn event(id: u64, frame: u64, p: [u64; 4]) -> EventRec {
        EventRec {
            id,
            us: frame * 22_000,
            frame: frame as u32,
            kind: EVENT_HEAVY_FAST,
            aux: 0,
            text: 0,
            thread: 0,
            p,
        }
    }

    #[test]
    fn placed_lists_are_summed_and_a_slow_placement_warned() {
        assert!(
            heavy_fast(&view(&[], &[])).is_empty(),
            "no events: nothing said"
        );
        let e = [
            event(1, 10, [1, 2, 10_000, 1_000]),
            event(2, 11, [0, 1, 5_000, 0]),
        ];
        let v = heavy_fast(&view(&[], &e));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.starts_with("4 heavy lists"), "{}", v[0].title);
        assert!(v[0].what.contains("15.0 ms"), "{}", v[0].what);
        let e = [event(1, 10, [1, 0, 10_000, 8_000])];
        let v = heavy_fast(&view(&[], &e));
        assert_eq!(v[0].severity, Severity::Warning, "{}", v[0].title);
        assert!(v[0].next.iter().any(|n| n.contains("MUD_TITLE_SLOW_CORES")));
    }
}
