//! `pool_lifetimes` (plan Phase G item 3, 2026-12-19): the blocks of
//! textures kept apart by lifetime (`MUD_POOL_LIFETIMES=1`, the GPU crate's
//! `pool`), from its events (code [`EVENT_LIFETIMES`] every 5 s: aux the
//! long-lived blocks started in the stretch; p = [short-lived blocks |
//! long-lived << 32, holes of the short-lived, holes of the long-lived,
//! moved copies placed among the long-lived | refused << 32 in the
//! stretch]; note = the line).
//!
//! The drive of 2026-12-19 (play-1797722252) ended with 2.9 GB of holes
//! (40 % of the blocks) and the card's use never falling. The pass mark:
//! holes at the end of 0.3 GB or less (10 % or less of the blocks).

use super::{Severity, Step, Verdict, View};
use crate::payload::unpack_u32x2;
use crate::schema::EventRec;

/// The event's code (the memory lane's reserved codes).
pub const EVENT_LIFETIMES: u16 = 148;
/// Holes at the end at or under which it passes.
pub const PASS_HOLES: u64 = 300 << 20;
/// Holes at the end from which it is a warning.
pub const WARN_HOLES: u64 = 1 << 30;
/// Holes in percent of the blocks from which it is a warning.
pub const WARN_PCT: u64 = 25;
/// The block size the share is taken with (the GPU crate's 32 MB blocks).
const BLOCK: u64 = 32 << 20;

fn mb(b: u64) -> u64 {
    b >> 20
}

/// An event's holes (both classes) and blocks (both classes).
fn holes_and_blocks(e: &EventRec) -> (u64, u64) {
    let [short, long] = unpack_u32x2(e.p[0]);
    (e.p[1] + e.p[2], short + long)
}

/// The detector.
pub fn pool_lifetimes(view: &View<'_>) -> Vec<Verdict> {
    let all: Vec<&EventRec> = view.events.iter().filter(|e| e.kind == EVENT_LIFETIMES).collect();
    let (Some(&last), Some(&peak)) = (all.last(), all.iter().max_by_key(|e| holes_and_blocks(e).0)) else {
        return Vec::new();
    };
    let (holes, blocks) = holes_and_blocks(last);
    let pct = (holes * 100).checked_div(blocks * BLOCK).unwrap_or(0);
    let (placed, refused) = all.iter().fold((0, 0), |(p, r), e| {
        let [a, b] = unpack_u32x2(e.p[3]);
        (p + a, r + b)
    });
    let started: u64 = all.iter().map(|e| u64::from(e.aux & 0x7fff)).sum();
    let [short, long] = unpack_u32x2(last.p[0]);
    let warn = holes >= WARN_HOLES || pct >= WARN_PCT;
    let severity = if warn { Severity::Warning } else { Severity::Info };
    let pass = if holes <= PASS_HOLES { "passes" } else { "misses" };
    let mut v = Verdict::new(
        severity,
        format!("texture blocks by lifetime: {} MB of holes at the end ({pct} % of the blocks; {pass} the 300 MB mark)", mb(holes)),
    );
    v.what = format!(
        "{} looks. At the end: short-lived {short} blocks with {} MB of holes, long-lived {long} blocks with {} MB. The most holes: \
         {} MB (frame {}). Moved copies placed among the long-lived {placed}, refused for want of a long-lived or empty block \
         {refused}; long-lived blocks started {started}.",
        all.len(),
        mb(last.p[1]),
        mb(last.p[2]),
        mb(holes_and_blocks(peak).0),
        peak.frame,
    );
    v.cause = if !warn {
        "streamed copies and the copies the repacking moves lie in blocks of their own: a streamed block empties as its cohort goes"
            .into()
    } else if refused > placed {
        "the repacking's moved copies were mostly refused (no long-lived or empty block with room): the streamed blocks they \
         would leave stay under half full"
            .into()
    } else if last.p[1] >= last.p[2] {
        "the holes are in the short-lived blocks: old copies only slots keep, or copies no sweep lets go, pin them".into()
    } else {
        "the holes are in the long-lived blocks: moved copies let go there are not packed again".into()
    };
    v.confidence = 0.7;
    v.frames = (u64::from(peak.frame), u64::from(last.frame));
    v.us = (peak.us, last.us);
    v.events = vec![peak.id, last.id];
    v.steps.push(Step { us: last.us, frame: u64::from(last.frame), text: format!("{} MB of holes in {blocks} blocks", mb(holes)) });
    if warn {
        v.next.push(
            "read the holes' line (MUD_POOL_HOLES) for the old copies only slots keep; the tile pool (plan item X6) is the next lever"
                .into(),
        );
    }
    v.key = "memory:pool_lifetimes".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;
    use crate::payload::pack_u32x2;

    const MB: u64 = 1 << 20;

    #[allow(clippy::too_many_arguments)]
    fn look(id: u64, frame: u32, short: u64, long: u64, short_holes: u64, long_holes: u64, placed: u64, refused: u64) -> EventRec {
        EventRec {
            id,
            us: u64::from(frame) * 100_000,
            frame,
            kind: EVENT_LIFETIMES,
            aux: 1 | 0x8000,
            text: 0,
            thread: 1,
            p: [pack_u32x2(short, long), short_holes, long_holes, pack_u32x2(placed, refused)],
        }
    }

    fn view(e: &[EventRec]) -> View<'_> {
        View { frames: &[], events: e, history: &[], source: Source::None, online: false }
    }

    #[test]
    fn nothing_without_the_switch() {
        assert!(pool_lifetimes(&view(&[])).is_empty());
    }

    #[test]
    fn few_holes_at_the_end_pass() {
        let e = [look(1, 10, 80, 20, 900 * MB, 100 * MB, 50, 0), look(2, 20, 60, 30, 150 * MB, 50 * MB, 40, 1)];
        let v = pool_lifetimes(&view(&e));
        assert_eq!((v.len(), v[0].severity), (1, Severity::Info));
        assert!(v[0].title.contains("200 MB of holes at the end") && v[0].title.contains("passes"), "{}", v[0].title);
        assert!(v[0].what.contains("The most holes: 1000 MB (frame 10)"), "{}", v[0].what);
        assert!(v[0].what.contains("placed among the long-lived 90, refused for want of a long-lived or empty block 1"), "{}", v[0].what);
        assert_eq!(v[0].events, vec![1, 2]);
    }

    #[test]
    fn large_holes_warn_and_name_the_class() {
        let e = [look(1, 10, 100, 10, 2048 * MB, 64 * MB, 10, 2)];
        let v = pool_lifetimes(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("misses"), "{}", v[0].title);
        assert!(v[0].cause.contains("short-lived"), "{}", v[0].cause);
        let refused = [look(1, 10, 100, 10, 2048 * MB, 64 * MB, 1, 30)];
        assert!(pool_lifetimes(&view(&refused))[0].cause.contains("refused"));
    }
}
