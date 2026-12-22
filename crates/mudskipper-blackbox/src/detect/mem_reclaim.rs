//! `holes_not_returned` (stage 4a P1, 2026-12-18): the holes of the blocks
//! of textures over the reclaim's line (512 MB, or 12 % of the blocks' bytes
//! where more: `mem_reclaim_line` when `MUD_HOLE_RECLAIM` runs, else worked
//! out from `vram_own_blocks`) for [`LONG_US`] or more with no block given
//! back: the holes are memory ours holds for nothing. With the reclaim or the
//! fixed aim (`MUD_VRAM_FIXED_AIM`, `mem_fixed_line`) on, an info line says
//! what they did: looks, slots re-pointed, blocks emptied, bytes repacked and
//! evacuated, seconds in use over the fixed line.

use super::{Severity, Step, Verdict, View};
use crate::schema::{Col, FrameRec, flags};

/// The least holes the reclaim starts at.
pub const LEAST: u64 = 512 << 20;
/// … or this share of the blocks' bytes, in percent, where more.
pub const PERCENT: u64 = 12;
/// Holes over the line this long with no block given back are a finding.
pub const LONG_US: u64 = 30_000_000;
/// Spans cited.
const WORST: usize = 8;

fn game(f: &FrameRec) -> bool {
    f.get(Col::Flags) & (flags::LOADING | flags::GENERATED | flags::OUR_MENU) == 0 && f.get(Col::FrameUs) > 0
}

/// The holes' line of a frame: the recorded one, else from the blocks' bytes.
pub fn line_of(f: &FrameRec) -> u64 {
    match f.get(Col::MemB0) {
        0 => LEAST.max(f.get(Col::VramOwnBlocks) / 100 * PERCENT),
        line => line,
    }
}

/// A run of game frames with the holes over their line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Span {
    pub first: u64,
    pub last: u64,
    pub us: (u64, u64),
    pub most_holes: u64,
    pub returned: u64,
    pub repacked: u64,
}

impl Span {
    pub fn long(&self) -> u64 {
        self.us.1.saturating_sub(self.us.0)
    }
}

/// Every span of the frames with the holes over their line.
pub fn spans(frames: &[FrameRec]) -> Vec<Span> {
    let mut out = Vec::new();
    let mut open: Option<Span> = None;
    for f in frames.iter().filter(|f| game(f)) {
        let holes = f.get(Col::VramHoles);
        if holes > 0 && holes > line_of(f) {
            let s = open.get_or_insert(Span { first: f.frame(), us: (f.time_us(), f.time_us()), ..Span::default() });
            s.last = f.frame();
            s.us.1 = f.time_us();
            s.most_holes = s.most_holes.max(holes);
            s.returned += f.get(Col::BlocksReturned);
            s.repacked += f.get(Col::MemD0);
        } else if let Some(s) = open.take() {
            out.push(s);
        }
    }
    out.extend(open);
    out
}

/// The detector.
pub fn holes_not_returned(view: &View<'_>) -> Vec<Verdict> {
    let mut out = Vec::new();
    let mb = |b: u64| b >> 20;
    let stuck: Vec<Span> = spans(view.frames).into_iter().filter(|s| s.long() >= LONG_US && s.returned == 0).collect();
    if !stuck.is_empty() {
        let mut v = Verdict::new(
            Severity::Warning,
            format!("texture-block holes stayed over the reclaim line with no block given back ({} span{})", stuck.len(), if stuck.len() == 1 { "" } else { "s" }),
        );
        let longest = stuck.iter().map(Span::long).max().unwrap_or(0);
        let most = stuck.iter().map(|s| s.most_holes).max().unwrap_or(0);
        v.what = format!(
            "the holes of the blocks of textures stood over 512 MB or 12 % of the blocks for {:.0} s at the longest (up to {} MB) and not one block went back to the system; {} MB repacked meanwhile.",
            longest as f64 / 1e6,
            mb(most),
            mb(stuck.iter().map(|s| s.repacked).sum())
        );
        v.cause = "blocks held by a few live or slot-pinned copies: the reclaim did not run (MUD_HOLE_RECLAIM off) or could not empty them".into();
        v.confidence = 0.6;
        v.frames = (stuck[0].first, stuck[stuck.len() - 1].last);
        v.us = (stuck[0].us.0, stuck[stuck.len() - 1].us.1);
        for s in stuck.iter().take(WORST) {
            v.steps.push(Step {
                us: s.us.0,
                frame: s.first,
                text: format!("frames {}-{}: {:.0} s, holes up to {} MB, {} MB repacked", s.first, s.last, s.long() as f64 / 1e6, mb(s.most_holes), mb(s.repacked)),
            });
        }
        v.next.push("Try MUD_HOLE_RECLAIM=1 (with MUD_VRAM_FIXED_AIM=1); watch mem_blocks_emptied, mem_slots_repointed and blocks_returned".into());
        v.key = "holes_not_returned".into();
        out.push(v);
    }
    // What the reclaim and the fixed aim did.
    let g: Vec<&FrameRec> = view.frames.iter().filter(|f| game(f)).collect();
    let sum = |c: Col| g.iter().map(|f| f.get(c)).sum::<u64>();
    let looks = sum(Col::MemC0);
    let fixed = g.iter().map(|f| f.get(Col::MemB1)).max().unwrap_or(0);
    if looks > 0 || fixed > 0 {
        let over_us: u64 = g
            .iter()
            .filter(|f| f.get(Col::MemB1) > 0 && f.get(Col::VramInUse) > f.get(Col::MemB1))
            .map(|f| f.get(Col::FrameUs))
            .sum();
        let peak = g.iter().map(|f| f.get(Col::VramInUse)).max().unwrap_or(0);
        let mut v = Verdict::new(Severity::Info, "memory lane: the hole reclaim and the fixed aim");
        v.what = format!(
            "reclaim looks {looks}, slots re-pointed {}, blocks emptied by the repacking {}, repacked {} MB, evacuated {} MB, blocks given back {}; fixed line {} MB (highest), in use over it {:.1} s, peak in use {} MB.",
            sum(Col::MemC1),
            sum(Col::MemC2),
            mb(sum(Col::MemD0)),
            mb(sum(Col::MemD1)),
            sum(Col::BlocksReturned),
            mb(fixed),
            over_us as f64 / 1e6,
            mb(peak)
        );
        v.cause = "MUD_HOLE_RECLAIM / MUD_VRAM_FIXED_AIM at work".into();
        v.confidence = 1.0;
        if let (Some(a), Some(b)) = (g.first(), g.last()) {
            v.frames = (a.frame(), b.frame());
            v.us = (a.time_us(), b.time_us());
        }
        v.key = "memory_lane_reclaim".into();
        out.push(v);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;

    const MB: u64 = 1 << 20;

    /// One frame a second: holes, blocks given back.
    fn frames(holes: &[(u64, u64)]) -> Vec<FrameRec> {
        holes
            .iter()
            .enumerate()
            .map(|(i, &(h, back))| {
                let mut f = FrameRec::ZERO;
                f.set(Col::Frame, i as u64 + 1);
                f.set(Col::TimeUs, (i as u64 + 1) * 1_000_000);
                f.set(Col::FrameUs, 16_000);
                f.set(Col::VramOwnBlocks, 7_744 * MB);
                f.set(Col::VramHoles, h);
                f.set(Col::BlocksReturned, back);
                f
            })
            .collect()
    }

    fn view(f: &[FrameRec]) -> Vec<Verdict> {
        holes_not_returned(&View { frames: f, events: &[], history: &[], source: Source::None, online: false })
    }

    #[test]
    fn the_line_is_512_mb_or_12_percent_of_the_blocks() {
        let mut f = FrameRec::ZERO;
        f.set(Col::VramOwnBlocks, 2_000 * MB);
        assert_eq!(line_of(&f), 512 * MB);
        f.set(Col::VramOwnBlocks, 7_744 * MB);
        assert_eq!(line_of(&f), 7_744 * MB / 100 * 12);
        f.set(Col::MemB0, 700 * MB);
        assert_eq!(line_of(&f), 700 * MB, "the recorded line");
    }

    /// Drive 3's tail: 3.1 GB of holes for 40 s, none given back.
    #[test]
    fn holes_over_the_line_with_nothing_given_back_are_a_finding() {
        let mut h = vec![(300 * MB, 0); 10];
        h.extend(vec![(3_114 * MB, 0); 40]);
        h.extend(vec![(300 * MB, 0); 5]);
        let f = frames(&h);
        let s = spans(&f);
        assert_eq!(s.len(), 1);
        assert_eq!((s[0].first, s[0].last, s[0].most_holes), (11, 50, 3_114 * MB));
        let v = view(&f);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].what.contains("39 s"), "{}", v[0].what);
        // Blocks went back: no finding. Short: no finding.
        let mut h2 = h.clone();
        h2[20].1 = 3;
        assert!(view(&frames(&h2)).is_empty());
        assert!(view(&frames(&[(3_114 * MB, 0); 20])).is_empty());
    }

    #[test]
    fn the_lane_summary_shows_when_the_reclaim_ran() {
        let mut f = frames(&[(300 * MB, 0); 5]);
        f[2].set(Col::MemC0, 4);
        f[2].set(Col::MemC1, 7);
        f[3].set(Col::MemB1, 13_500 * MB);
        f[3].set(Col::VramInUse, 14_000 * MB);
        let v = view(&f);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].what.contains("reclaim looks 4, slots re-pointed 7") && v[0].what.contains("fixed line 13500 MB"), "{}", v[0].what);
        assert!(v[0].what.contains("over it 0.0 s"), "{}", v[0].what);
    }
}
