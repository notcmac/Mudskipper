//! The card's memory outside the textures and targets, split at the peak
//! (lane mem-4a4, 2026-12-18), so the policy line's "the rest" is never one
//! figure again: windows in blocks and loose, title buffers' card sides,
//! the buffer blocks' slack (of it empty blocks kept ahead), the upload
//! rings, the depth twins, the graphics heap's twin, descriptor heaps, RT,
//! other objects of ours and what nothing notes (the driver, pipelines,
//! command memory). One info line; the switches that trim the slack and
//! the rings (on by default since 2026-12-18) are named when they hold
//! much and the run had them otherwise.

use super::{Severity, Step, Verdict, View};
use crate::schema::{Col, FrameRec, flags};

/// Slack or rings over this (bytes) name their switch.
pub const WORTH: u64 = 96 << 20;

fn game(f: &FrameRec) -> bool {
    f.get(Col::Flags) & (flags::LOADING | flags::GENERATED | flags::OUR_MENU) == 0 && f.get(Col::VramInUse) > 0
}

fn mb(b: u64) -> u64 {
    b >> 20
}

/// Empty buffer blocks kept ahead in this run: the value in use the session
/// noted (meta `settings.buffer_blocks_ahead`), else its variable, else 1
/// (the default since 2026-12-18; 4 before, at most 4).
pub(super) fn blocks_ahead(view: &View<'_>) -> u64 {
    let parse = |v: &str| v.trim().parse::<u64>().ok().map(|n| n.min(4));
    view.meta("settings.buffer_blocks_ahead")
        .and_then(parse)
        .or_else(|| view.switch("MUD_BUFFER_BLOCKS_AHEAD").as_deref().and_then(parse))
        .unwrap_or(1)
}

/// One info verdict at the frame of the most VRAM in use, with the split.
/// Nothing in sessions without the lane's columns (all zero).
pub fn rest_split(view: &View<'_>) -> Vec<Verdict> {
    let lane = [Col::MemVramWindowsLoose, Col::MemVramBufferBlockSlack, Col::MemVramUploadRings, Col::MemVramDepthTwins];
    let frames: Vec<&FrameRec> = view.frames.iter().filter(|f| game(f)).collect();
    if !frames.iter().any(|f| lane.iter().any(|&c| f.get(c) > 0)) {
        return Vec::new();
    }
    let (Some(first), Some(last)) = (frames.first(), frames.last()) else { return Vec::new() };
    let Some(peak) = frames.iter().max_by_key(|f| f.get(Col::VramInUse)).copied() else { return Vec::new() };
    let g = |c: Col| peak.get(c);
    let windows = g(Col::VramOwnWindows);
    let loose = g(Col::MemVramWindowsLoose).min(windows);
    let slack = g(Col::MemVramBufferBlockSlack);
    let empty = g(Col::MemVramBufferBlocksEmpty).min(slack);
    let rings = g(Col::MemVramUploadRings);
    let twins = g(Col::MemVramDepthTwins);
    let rest = [Col::VramOwnTwin, Col::VramOwnDescriptors, Col::VramOwnRt, Col::VramOwnOther, Col::VramOwnHashes, Col::VramOwnCpuWritten, Col::VramUnknown]
        .map(g)
        .iter()
        .sum::<u64>();
    let mut v = Verdict::new(
        Severity::Info,
        format!(
            "VRAM beyond textures and targets at the peak: windows {:.2} GB, card sides {:.2} GB, the rest {:.2} GB ({:.2} GB nothing notes)",
            windows as f64 / f64::from(1 << 30),
            g(Col::VramOwnCopies) as f64 / f64::from(1 << 30),
            rest as f64 / f64::from(1 << 30),
            g(Col::VramUnknown) as f64 / f64::from(1 << 30),
        ),
    );
    v.what = format!(
        "At frame {} ({} MB in use): windows {} MB ({} MB in blocks, {} MB loose); title buffers' card sides and copies {} MB; \
         buffer blocks' slack {} MB ({} MB whole empty blocks kept ahead); upload and send rings {} MB; depth twins {} MB (of \
         the targets' {} MB); the rest: the graphics heap's twin {}, descriptor heaps {}, RT structures {}, other buffers the \
         CPU writes {}, other objects of ours {}, hash buffers {}, nothing notes (driver, pipelines, command memory) {} MB.",
        peak.frame(),
        mb(g(Col::VramInUse)),
        mb(windows),
        mb(windows - loose),
        mb(loose),
        mb(g(Col::VramOwnCopies)),
        mb(slack),
        mb(empty),
        mb(rings),
        mb(twins),
        mb(g(Col::VramOwnTargets)),
        mb(g(Col::VramOwnTwin)),
        mb(g(Col::VramOwnDescriptors)),
        mb(g(Col::VramOwnRt)),
        mb(g(Col::VramOwnCpuWritten)),
        mb(g(Col::VramOwnOther)),
        mb(g(Col::VramOwnHashes)),
        mb(g(Col::VramUnknown)),
    );
    v.cause = "the ledger's makers by owner (MUD_VRAM_LEDGER), split by the memory lane's columns".into();
    v.confidence = 0.9;
    v.frames = (first.frame(), last.frame());
    v.us = (first.time_us(), last.time_us());
    v.steps.push(Step { us: peak.time_us(), frame: peak.frame(), text: format!("peak {} MB in use", mb(g(Col::VramInUse))) });
    // (Both on by default since 2026-12-18, 1 block ahead and the trim:
    // named only where the run had them otherwise.)
    if empty >= WORTH && blocks_ahead(view) > 1 {
        v.next.push(format!(
            "MUD_BUFFER_BLOCKS_AHEAD was {} in this run: remove it (1 by default since 2026-12-18; {} MB of empty buffer blocks kept ahead)",
            blocks_ahead(view),
            mb(empty)
        ));
    }
    if rings >= WORTH && view.default_on_was_off("MUD_UP_COPY_TRIM", "up_copy_trim") {
        v.next.push(format!(
            "MUD_UP_COPY_TRIM was OFF in this run: remove it (on by default since 2026-12-18; {} MB of upload rings on the card)",
            mb(rings)
        ));
    }
    v.key = "memory:vram_rest_split".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;

    fn view(f: &[FrameRec]) -> View<'_> {
        View { frames: f, events: &[], history: &[], source: Source::None, online: false }
    }

    fn frames(n: u64, lane: bool) -> Vec<FrameRec> {
        (0..n)
            .map(|i| {
                let mut f = FrameRec::ZERO;
                f.set(Col::Frame, i);
                f.set(Col::TimeUs, i * 100_000);
                f.set(Col::FrameUs, 100_000);
                f.set(Col::VramInUse, (13_000 + i) << 20);
                f.set(Col::VramOwnWindows, 2_236 << 20);
                f.set(Col::VramOwnCopies, 1_038 << 20);
                f.set(Col::VramUnknown, 1_009 << 20);
                f.set(Col::VramOwnRt, 876 << 20);
                if lane {
                    f.set(Col::MemVramWindowsLoose, 1_116 << 20);
                    f.set(Col::MemVramBufferBlockSlack, 314 << 20);
                    f.set(Col::MemVramBufferBlocksEmpty, 256 << 20);
                    f.set(Col::MemVramUploadRings, 208 << 20);
                    f.set(Col::MemVramDepthTwins, 186 << 20);
                }
                f
            })
            .collect()
    }

    #[test]
    fn nothing_without_the_lane_columns() {
        assert!(rest_split(&view(&frames(10, false))).is_empty());
    }

    #[test]
    fn the_peak_is_split_and_the_default_switches_not_named() {
        let f = frames(20, true);
        let v = rest_split(&view(&f));
        assert_eq!((v.len(), v[0].severity), (1, Severity::Info));
        assert!(v[0].what.starts_with("At frame 19 (13019 MB in use)"), "{}", v[0].what);
        assert!(v[0].what.contains("windows 2236 MB (1120 MB in blocks, 1116 MB loose)"), "{}", v[0].what);
        assert!(v[0].what.contains("slack 314 MB (256 MB whole empty"), "{}", v[0].what);
        assert!(v[0].what.contains("nothing notes (driver, pipelines, command memory) 1009 MB"), "{}", v[0].what);
        // (Both on by default since 2026-12-18: not suggested.)
        assert!(v[0].next.is_empty(), "{:?}", v[0].next);
    }
}
