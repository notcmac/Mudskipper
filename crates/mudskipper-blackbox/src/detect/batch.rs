//! `multi_frame_batch` (2026-12-18): a game frame whose draws are more than
//! [`TIMES`] the median of the [`WINDOW`] game frames before it while the next
//! frame draws under [`NEXT_SHARE`] of that median: the title (or our line)
//! put two frames' work into one, so one frame is long and the next nearly
//! empty. Told apart from other long frames because the fix is pacing, not
//! the card or memory.

use super::{Severity, Step, Verdict, View};
use crate::schema::{Col, FrameRec, flags};

/// Game frames before a frame whose median draws are its usual.
pub const WINDOW: usize = 60;
/// A batch draws more than this many times the usual …
pub const TIMES: u64 = 2;
/// … and the next frame under this share of it.
pub const NEXT_SHARE: f64 = 0.10;
/// Long frames: this many µs or more.
pub const LONG_US: u64 = 100_000;
/// Batches cited.
const WORST: usize = 10;

fn game(f: &FrameRec) -> bool {
    f.get(Col::Flags) & (flags::LOADING | flags::GENERATED | flags::OUR_MENU) == 0 && f.get(Col::FrameUs) > 0
}

/// One batch: the frame, its draws, the usual draws, the next frame's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Batch {
    pub frame: u64,
    pub us: u64,
    pub frame_us: u64,
    pub draws: u64,
    pub usual: u64,
    pub next_draws: u64,
}

/// Every batch in the frames.
pub fn batches(frames: &[FrameRec]) -> Vec<Batch> {
    let g: Vec<&FrameRec> = frames.iter().filter(|f| game(f)).collect();
    let mut out = Vec::new();
    let mut win: Vec<u64> = Vec::with_capacity(WINDOW);
    for i in WINDOW..g.len().saturating_sub(1) {
        let draws = g[i].get(Col::Draws);
        win.clear();
        win.extend(g[i - WINDOW..i].iter().map(|f| f.get(Col::Draws)));
        let mid = win.len() / 2;
        let usual = *win.select_nth_unstable(mid).1;
        if usual == 0 || draws <= usual * TIMES {
            continue;
        }
        let next = g[i + 1].get(Col::Draws);
        if (next as f64) < usual as f64 * NEXT_SHARE {
            out.push(Batch { frame: g[i].frame(), us: g[i].time_us(), frame_us: g[i].get(Col::FrameUs), draws, usual, next_draws: next });
        }
    }
    out
}

/// The detector.
pub fn multi_frame_batch(view: &View<'_>) -> Vec<Verdict> {
    let b = batches(view.frames);
    if b.is_empty() {
        return Vec::new();
    }
    let long = view.frames.iter().filter(|f| game(f) && f.get(Col::FrameUs) >= LONG_US).count();
    let long_batches = b.iter().filter(|x| x.frame_us >= LONG_US).count();
    let mut v = Verdict::new(
        if long_batches > 0 { Severity::Warning } else { Severity::Info },
        format!("{} multi-frame batch{}: two frames' draws in one, the next nearly empty", b.len(), if b.len() == 1 { "" } else { "es" }),
    );
    let frames: Vec<String> = b.iter().take(WORST).map(|x| x.frame.to_string()).collect();
    v.what = format!(
        "{} game frame{} drew more than {TIMES} times the median of the {WINDOW} game frames before and the next frame under {:.0} % of it (frames {}{}); {long_batches} of the {long} frames of {} ms or more are batches.",
        b.len(),
        if b.len() == 1 { "" } else { "s" },
        NEXT_SHARE * 100.0,
        frames.join(", "),
        if b.len() > WORST { ", …" } else { "" },
        LONG_US / 1000
    );
    v.cause = "the title's work for two frames reached one present (late submits batched), so one frame carries both".into();
    v.confidence = 0.7;
    v.frames = (b[0].frame, b[b.len() - 1].frame);
    v.us = (b[0].us, b[b.len() - 1].us);
    let mut worst: Vec<&Batch> = b.iter().collect();
    worst.sort_by_key(|x| std::cmp::Reverse(x.frame_us));
    for x in worst.into_iter().take(WORST) {
        v.steps.push(Step {
            us: x.us,
            frame: x.frame,
            text: format!(
                "frame {}: {} draws (usual {}), the next {} draws; {:.1} ms",
                x.frame,
                x.draws,
                x.usual,
                x.next_draws,
                x.frame_us as f64 / 1000.0
            ),
        });
    }
    v.steps.sort_by_key(|s| s.us);
    v.next.push("Look at the title's present pacing around these frames (present_late_us, wait_queue_us): the work came late, not slow".into());
    v.key = "multi_frame_batch".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;

    fn frames(draws: &[u64]) -> Vec<FrameRec> {
        draws
            .iter()
            .enumerate()
            .map(|(i, d)| {
                let mut f = FrameRec::ZERO;
                f.set(Col::Frame, i as u64 + 1);
                f.set(Col::TimeUs, (i as u64 + 1) * 16_000);
                f.set(Col::FrameUs, if *d > 10_000 { 120_000 } else { 16_000 });
                f.set(Col::Draws, *d);
                f
            })
            .collect()
    }

    #[test]
    fn a_double_frame_then_an_empty_one_is_a_batch() {
        let mut d = vec![6_000u64; 200];
        d[100] = 13_000;
        d[101] = 100;
        // Twice the draws but the next frame normal: no batch.
        d[150] = 13_000;
        let f = frames(&d);
        let b = batches(&f);
        assert_eq!(b.len(), 1);
        assert_eq!((b[0].frame, b[0].usual, b[0].next_draws), (101, 6_000, 100));
        let v = multi_frame_batch(&View { frames: &f, events: &[], history: &[], source: Source::None, online: false });
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].what.contains("1 of the 2 frames of 100 ms or more are batches"), "{}", v[0].what);
        // Loading frames are not game frames.
        let mut f = f;
        f[100].set(Col::Flags, flags::LOADING);
        assert!(batches(&f).is_empty());
    }

    #[test]
    fn without_draw_counts_nothing() {
        assert!(batches(&frames(&[0; 300])).is_empty());
    }
}
