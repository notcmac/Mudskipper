//! Cut plan G-K4 / X10 (2026-12-25): the CMAC engine's phase-78 ray tracing structure builds
//! moved to its second host queue (`CMAC_AMD_RT_BUILD_QUEUE`, AMD cards), from its
//! `rt_build_queue` events (979, the GPU crate's `rtq::line`): how many build calls moved, how
//! many stayed inline and why, and whether graphics work ran beside the builds before the
//! graphics queue waited for them. Moved calls with nothing beside them buy nothing and cost a
//! hand-off each.

use super::{Severity, Verdict, View};
use crate::payload::unpack_u16x4;
use crate::schema::{AUX_FRAMES, EventKind, EventRec};

/// The windows' sixteen fields a frame, weighed by their frames, and the frames.
fn sums(windows: &[&EventRec]) -> ([f64; 16], u64) {
    let frames: u64 = windows.iter().map(|e| u64::from(e.aux & AUX_FRAMES)).sum();
    let mut out = [0.0; 16];
    for e in windows {
        let w = f64::from(e.aux & AUX_FRAMES);
        for (i, word) in e.p.iter().enumerate() {
            for (j, v) in unpack_u16x4(*word).into_iter().enumerate() {
                out[4 * i + j] += v as f64 / 10.0 * w;
            }
        }
    }
    (out.map(|v| v / frames.max(1) as f64), frames)
}

/// One verdict over every window: info, or a warning where calls moved and no list ran beside
/// them before the wait.
pub fn rt_build_queue(view: &View<'_>) -> Vec<Verdict> {
    let windows: Vec<&EventRec> = view.events_of(EventKind::RtBuildQueue).filter(|e| e.aux & AUX_FRAMES > 0).collect();
    let (Some(first), Some(last)) = (windows.first(), windows.last()) else {
        return Vec::new();
    };
    let (s, frames) = sums(&windows);
    let [moved, kept, sent, inline] = [s[0], s[1], s[2], s[3]];
    let [phase, rehydrate, compute, path] = [s[4], s[5], s[6], s[7]];
    let [scratch, unseen, no_list, beside] = [s[8], s[9], s[10], s[11]];
    let [w_structures, w_phase, w_kept, waits] = [s[12], s[13], s[14], s[15]];
    let idle = sent > 0.0 && beside < 0.05;
    let mut v = Verdict::new(
        if idle { Severity::Warning } else { Severity::Info },
        format!(
            "rt build queue a frame: {moved:.1} build calls moved, {kept:.1} kept inline; {beside:.1} lists ran beside \
             the builds, {waits:.1} graphics waits for them"
        ),
    );
    v.what = format!(
        "Over {frames} frames in {} windows: {moved:.1} phase-78 build calls a frame recorded on a side list and \
         {sent:.1} side lists sent to the second host queue ({inline:.1} run inline at their submission); {kept:.1} \
         kept inline: another phase {phase:.1}, rehydrate {rehydrate:.1}, a compute list {compute:.1}, a path not \
         covered {path:.1}, no scratch of the title's {scratch:.1}, memory the counter cannot see {unseen:.1}, no host \
         list or a carrier's {no_list:.1}. The graphics queue waited {waits:.1} times a frame for the builds (before a list reading \
         or writing structures {w_structures:.1}, of another phase {w_phase:.1}, a side list kept {w_kept:.1}), \
         after {beside:.1} lists ran beside them.",
        windows.len()
    );
    v.cause = if idle {
        "the graphics queue waited for the builds before any partner list ran: the move overlaps nothing and costs a \
         hand-off per call"
            .into()
    } else {
        "the builds run on the second host queue while the partner phases' lists run on graphics".into()
    };
    v.confidence = 0.8;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.next.push("compare a CMAC_CARD_TIMES pair with the switch off and on: phase 78, the frame time and its lows".into());
    if idle {
        v.next.push("leave CMAC_AMD_RT_BUILD_QUEUE off: the work after the builds is not proven apart from them".into());
    }
    v.key = "speed:rt_build_queue".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;
    use crate::payload::pack_u16x4;

    fn rec(id: u64, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id, us: id * 1000, frame: id as u32, kind: EventKind::RtBuildQueue as u16, aux, text: 0, p, ..Default::default() }
    }

    fn view(e: &[EventRec]) -> Vec<Verdict> {
        rt_build_queue(&View { frames: &[], events: e, history: &[], source: Source::None, online: false })
    }

    #[test]
    fn windows_are_weighed_by_their_frames_and_overlap_is_info() {
        let e = [
            // 100 frames: 2.5 moved, 0.5 kept (phase), 2.5 sent; 3 lists beside, 2.5 waits (phase).
            rec(1, 100, [pack_u16x4(25, 5, 25, 0), pack_u16x4(5, 0, 0, 0), pack_u16x4(0, 0, 0, 30), pack_u16x4(0, 25, 0, 25)]),
            // 300 frames: nothing moved.
            rec(2, 300, [0, 0, 0, 0]),
        ];
        let v = view(&e);
        assert_eq!(v.len(), 1);
        // Moved 2.5·100 / 400 = 0.625; beside 3·100 / 400 = 0.75.
        assert!(v[0].title.contains("0.6 build calls moved, 0.1 kept inline; 0.8 lists ran beside"), "{}", v[0].title);
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].what.contains("Over 400 frames in 2 windows"), "{}", v[0].what);
        assert_eq!(v[0].key, "speed:rt_build_queue");
    }

    #[test]
    fn moved_builds_with_nothing_beside_them_warn() {
        let e = [rec(1, 100, [pack_u16x4(20, 0, 20, 0), 0, 0, pack_u16x4(0, 20, 0, 20)])];
        let v = view(&e);
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].cause.contains("overlaps nothing"), "{}", v[0].cause);
    }

    #[test]
    fn nothing_says_nothing() {
        assert!(view(&[]).is_empty());
        assert!(view(&[rec(1, 0, [pack_u16x4(20, 0, 20, 0), 0, 0, 0])]).is_empty());
    }
}
