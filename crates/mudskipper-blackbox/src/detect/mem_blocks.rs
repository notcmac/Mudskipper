//! `blocks_per_second` (lane mem-4a5, 2026-12-19): why the blocks of
//! textures grow and what keeps their holes, second by second.
//!
//! - **Blocks made beside holes kept from new pieces**: seconds in which
//!   blocks of textures were made (`lane_mem_blocks_made`) while the holes
//!   stood at 512 MB or more and blocks were kept from new pieces
//!   (`lane_mem_blocks_draining`, the hole reclaim's 10 s marks). In the
//!   drive play-1797638798 the blocks went 185 → 269 in 15 s so, with 0.2-1.4
//!   GB of holes the burst could not use. A warning.
//! - **Blocks pinned**: blocks under half full the repacking cannot empty for
//!   bytes no current copy nor known owner holds (`lane_mem_pinned_blocks`,
//!   `lane_mem_pinner_bytes`): the most at once. A warning from 32 blocks.
//! - **The blocks by the second** (info): the second with the most blocks
//!   made, the bytes placed then, and with `MUD_VRAM_STEADY` its presses and
//!   seconds pressed.

use super::{Severity, Step, Verdict, View};
use crate::schema::{Col, FrameRec, flags};

/// Holes this large while blocks are made count.
pub const HOLES_LEAST: u64 = 512 << 20;
/// Pinned blocks at once from which they are a finding.
pub const PINNED_LEAST: u64 = 32;
/// Seconds cited.
const WORST: usize = 8;

fn game(f: &FrameRec) -> bool {
    f.get(Col::Flags) & (flags::LOADING | flags::GENERATED | flags::OUR_MENU) == 0 && f.get(Col::FrameUs) > 0
}

/// One second of game frames.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sec {
    pub first: u64,
    pub us: u64,
    pub made: u64,
    pub placed: u64,
    pub holes: u64,
    pub draining: u64,
    pub pinned: u64,
    pub pinner_bytes: u64,
    pub presses: u64,
    pub pressed: bool,
    pub in_use: u64,
}

/// The game frames by the second of their time.
pub fn seconds(frames: &[FrameRec]) -> Vec<Sec> {
    let mut out: Vec<Sec> = Vec::new();
    for f in frames.iter().filter(|f| game(f)) {
        let s = f.time_us() / 1_000_000;
        if out.last().is_none_or(|l| l.us / 1_000_000 != s) {
            out.push(Sec { first: f.frame(), us: f.time_us(), ..Sec::default() });
        }
        let Some(l) = out.last_mut() else { continue };
        l.made += f.get(Col::MemBlocksMade);
        l.placed += f.get(Col::MemPlacedBytes);
        l.presses += f.get(Col::MemSteadyPresses);
        l.holes = l.holes.max(f.get(Col::VramHoles));
        l.draining = l.draining.max(f.get(Col::MemBlocksDraining));
        l.pinned = l.pinned.max(f.get(Col::MemPinnedBlocks));
        l.pinner_bytes = l.pinner_bytes.max(f.get(Col::MemPinnerBytes));
        l.pressed |= f.get(Col::MemSteadyPressed) != 0;
        l.in_use = l.in_use.max(f.get(Col::VramInUse));
    }
    out
}

/// The detector.
pub fn blocks_per_second(view: &View<'_>) -> Vec<Verdict> {
    let mut out = Vec::new();
    let mb = |b: u64| b >> 20;
    let secs = seconds(view.frames);
    if secs.is_empty() {
        return out;
    }
    let span = |v: &mut Verdict, a: &Sec, b: &Sec| {
        v.frames = (a.first, b.first);
        v.us = (a.us, b.us);
    };
    // Blocks made beside holes kept from new pieces.
    let beside: Vec<&Sec> = secs.iter().filter(|s| s.made > 0 && s.holes >= HOLES_LEAST && s.draining > 0).collect();
    if let (Some(a), Some(b)) = (beside.first(), beside.last()) {
        let made: u64 = beside.iter().map(|s| s.made).sum();
        let mut v = Verdict::new(
            Severity::Warning,
            format!("{made} blocks of textures made beside holes kept from new pieces ({} s)", beside.len()),
        );
        v.what = format!(
            "in {} seconds blocks of textures were made while the holes stood at {} MB or more and up to {} blocks were kept from new pieces: {} MB of new blocks the holes could have held.",
            beside.len(),
            mb(HOLES_LEAST),
            beside.iter().map(|s| s.draining).max().unwrap_or(0),
            made * 32
        );
        v.cause = "the hole reclaim's 10 s marks on the blocks it empties (MUD_HOLE_RECLAIM) during a streaming burst".into();
        v.confidence = 0.7;
        span(&mut v, a, b);
        let mut worst = beside.clone();
        worst.sort_by_key(|s| std::cmp::Reverse(s.made));
        for s in worst.iter().take(WORST) {
            v.steps.push(Step {
                us: s.us,
                frame: s.first,
                text: format!("{} blocks made, {} MB placed, holes {} MB, {} blocks kept from new pieces", s.made, mb(s.placed), mb(s.holes), s.draining),
            });
        }
        v.next.push("MUD_VRAM_STEADY=1 sets no such marks (and repacks only while no block was made for 5 s)".into());
        v.key = "blocks_beside_kept_holes".into();
        out.push(v);
    }
    // Blocks pinned.
    if let Some(p) = secs.iter().max_by_key(|s| (s.pinned, s.pinner_bytes))
        && p.pinned >= PINNED_LEAST
    {
        let mut v = Verdict::new(
            Severity::Warning,
            format!("{} blocks of textures under half full pinned by {} MB nothing known holds", p.pinned, mb(p.pinner_bytes)),
        );
        v.what = format!(
            "at the worst second {} blocks under half full held {} MB that is neither a current copy nor an old copy, a replaced copy or one moving: the repacking cannot empty those blocks, and their holes (up to {} MB) go back only when those bytes go.",
            p.pinned,
            mb(p.pinner_bytes),
            p.pinned * 32 - mb(p.pinner_bytes).min(p.pinned * 32)
        );
        v.cause = "copies let go but still referenced (lists waiting their bury lag, slots of textures the title released), or pieces of no title texture".into();
        v.confidence = 0.5;
        span(&mut v, p, p);
        v.next.push("The steady line ('the steady texture blocks') gives how many of those bytes are older than 60 s: old ones are held, not passing".into());
        v.key = "blocks_pinned".into();
        out.push(v);
    }
    // The blocks by the second.
    let made: u64 = secs.iter().map(|s| s.made).sum();
    let presses: u64 = secs.iter().map(|s| s.presses).sum();
    let pressed = secs.iter().filter(|s| s.pressed).count();
    if made > 0 || presses > 0 {
        let top = secs.iter().max_by_key(|s| s.made).copied().unwrap_or_default();
        let placed: u64 = secs.iter().map(|s| s.placed).sum();
        let mut v = Verdict::new(Severity::Info, "memory lane: the blocks of textures by the second");
        v.what = format!(
            "{made} blocks made ({} MB), {} MB of pieces placed; the most in a second {} blocks with {} MB placed and holes {} MB; MUD_VRAM_STEADY presses {presses}, {pressed} s pressed; peak in use {} MB.",
            made * 32,
            mb(placed),
            top.made,
            mb(top.placed),
            mb(top.holes),
            mb(secs.iter().map(|s| s.in_use).max().unwrap_or(0))
        );
        v.cause = "streaming bursts make blocks once the holes no longer hold their pieces".into();
        v.confidence = 1.0;
        if let (Some(a), Some(b)) = (secs.first(), secs.last()) {
            span(&mut v, a, b);
        }
        v.key = "blocks_by_second".into();
        out.push(v);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;

    const MB: u64 = 1 << 20;

    /// Two frames a second: (blocks made, holes, draining, pinned, pinning bytes, pressed).
    fn frames(secs: &[(u64, u64, u64, u64, u64, u64)]) -> Vec<FrameRec> {
        let mut out = Vec::new();
        for (i, &(made, holes, draining, pinned, bytes, pressed)) in secs.iter().enumerate() {
            for half in 0..2u64 {
                let mut f = FrameRec::ZERO;
                let n = i as u64 * 2 + half;
                f.set(Col::Frame, n + 1);
                f.set(Col::TimeUs, (i as u64 + 1) * 1_000_000 + half * 500_000);
                f.set(Col::FrameUs, 16_000);
                f.set(Col::MemBlocksMade, if half == 0 { made } else { 0 });
                f.set(Col::MemPlacedBytes, 20 * MB);
                f.set(Col::VramHoles, holes);
                f.set(Col::MemBlocksDraining, draining);
                f.set(Col::MemPinnedBlocks, pinned);
                f.set(Col::MemPinnerBytes, bytes);
                f.set(Col::MemSteadyPressed, pressed);
                f.set(Col::MemSteadyPresses, u64::from(pressed != 0 && half == 0 && i == 0));
                f.set(Col::VramInUse, 18_000 * MB);
                out.push(f);
            }
        }
        out
    }

    fn view(f: &[FrameRec]) -> Vec<Verdict> {
        blocks_per_second(&View { frames: f, events: &[], history: &[], source: Source::None, online: false })
    }

    #[test]
    fn seconds_sum_the_counts_and_keep_the_levels_at_their_most() {
        let s = seconds(&frames(&[(3, 900 * MB, 60, 0, 0, 0), (0, 100 * MB, 0, 0, 0, 0)]));
        assert_eq!(s.len(), 2);
        assert_eq!((s[0].made, s[0].placed, s[0].holes, s[0].draining), (3, 40 * MB, 900 * MB, 60));
        assert_eq!(s[1].made, 0);
    }

    /// The drive's burst under the reclaim: blocks made beside 1.4 GB of
    /// holes with 75 blocks kept from new pieces.
    #[test]
    fn blocks_made_beside_kept_holes_are_a_warning() {
        let v = view(&frames(&[(1, 200 * MB, 0, 0, 0, 0), (14, 1_400 * MB, 75, 0, 0, 0), (7, 1_049 * MB, 70, 0, 0, 0)]));
        let w: Vec<_> = v.iter().filter(|v| v.key == "blocks_beside_kept_holes").collect();
        assert_eq!(w.len(), 1);
        assert!(w[0].title.starts_with("21 blocks"), "{}", w[0].title);
        assert_eq!(w[0].steps[0].frame, 3, "the worst second first");
        // Without the marks: no warning, the info line only.
        let v = view(&frames(&[(14, 1_400 * MB, 0, 0, 0, 0)]));
        assert!(v.iter().all(|v| v.key != "blocks_beside_kept_holes"));
        assert!(v.iter().any(|v| v.key == "blocks_by_second" && v.what.contains("14 blocks made")));
    }

    /// The drive's end: 74 blocks under half full pinned by 85 MB.
    #[test]
    fn many_pinned_blocks_are_a_warning() {
        let v = view(&frames(&[(0, 2_800 * MB, 0, 74, 85 * MB, 0)]));
        let w: Vec<_> = v.iter().filter(|v| v.key == "blocks_pinned").collect();
        assert_eq!(w.len(), 1);
        assert!(w[0].title.starts_with("74 blocks") && w[0].title.contains("85 MB"), "{}", w[0].title);
        assert!(view(&frames(&[(0, 2_800 * MB, 0, 8, 9 * MB, 0)])).iter().all(|v| v.key != "blocks_pinned"));
    }

    #[test]
    fn the_info_line_counts_the_presses() {
        let v = view(&frames(&[(0, 0, 0, 0, 0, 1), (0, 0, 0, 0, 0, 1), (0, 0, 0, 0, 0, 0)]));
        let i: Vec<_> = v.iter().filter(|v| v.key == "blocks_by_second").collect();
        assert_eq!(i.len(), 1);
        assert!(i[0].what.contains("presses 1, 2 s pressed"), "{}", i[0].what);
        assert!(view(&frames(&[(0, 0, 0, 0, 0, 0)])).is_empty());
    }
}
