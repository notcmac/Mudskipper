//! Cut plan T7 (2026-12-25, map M07 section 5.6): the hand-offs between the
//! CMAC engine's two host queues a frame, from its `queue_handoffs` events
//! (960, the GPU crate's `queues::handoffs_report`, with `CMAC_CARD_TIMES`
//! in any build): the submissions each queue had, and the waits each was
//! told to make for the other, by reason. Every wait is a cross-queue sync
//! point; an async-compute change that raises them should show it here.

use super::{Severity, Verdict, View};
use crate::payload::unpack_u16x4;
use crate::schema::{AUX_FRAMES, EventKind, EventRec};

/// The windows' sixteen fields a frame, weighed by their frames (the
/// event's words in order, four fields each), and the frames.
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

/// One info verdict over every window.
pub fn queue_handoffs(view: &View<'_>) -> Vec<Verdict> {
    let windows: Vec<&EventRec> = view.events_of(EventKind::QueueHandoffs).filter(|e| e.aux & AUX_FRAMES > 0).collect();
    let (Some(first), Some(last)) = (windows.first(), windows.last()) else {
        return Vec::new();
    };
    let (s, frames) = sums(&windows);
    let [g_prepared, g_sent, k_prepared, k_sent] = [s[0], s[1], s[2], s[3]];
    let [g_title, g_shared, g_send, g_untold] = [s[4], s[5], s[6], s[7]];
    let [k_title, k_shared, k_send, k_untold] = [s[8], s[9], s[10], s[11]];
    let [g_setup, k_setup, k_fetch, settled] = [s[12], s[13], s[14], s[15]];
    let g_waits = g_title + g_shared + g_send + g_untold + g_setup;
    let k_waits = k_title + k_shared + k_send + k_untold + k_setup + k_fetch;
    let mut v = Verdict::new(
        Severity::Info,
        format!(
            "host queue hand-offs a frame: graphics {g_sent:.1} submissions sent, {g_waits:.1} waits for compute; compute \
             {k_sent:.1} sent, {k_waits:.1} waits for graphics"
        ),
    );
    v.what = format!(
        "Over {frames} frames in {} windows: graphics {g_prepared:.1} submissions prepared and {g_sent:.1} sent a frame, \
         waiting for compute flights for the title's value waits {g_title:.1}, a texture or range both touch \
         {g_shared:.1}, a send {g_send:.1}, could not tell {g_untold:.1}, a title list's wait for earlier work \
         {g_setup:.1}; compute {k_prepared:.1} prepared and {k_sent:.1} sent, waiting for the graphics queue for the \
         title's value waits {k_title:.1}, a texture or range {k_shared:.1}, the sends ahead {k_send:.1}, could not tell \
         {k_untold:.1}, earlier work {k_setup:.1}, the relay's fetch {k_fetch:.1}; {settled:.1} settles with compute \
         flights in the air.",
        windows.len()
    );
    v.cause = "each wait for the other host queue is a cross-queue sync point on the card".into();
    v.confidence = 0.8;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.next.push(
        "compare against a run with the change under test: more submissions or waits a frame cost a sync point each".into(),
    );
    v.key = "speed:queue_handoffs".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;
    use crate::payload::pack_u16x4;

    fn rec(id: u64, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id, us: id * 1000, frame: id as u32, kind: EventKind::QueueHandoffs as u16, aux, text: 0, p, ..Default::default() }
    }

    fn view(e: &[EventRec]) -> Vec<Verdict> {
        queue_handoffs(&View { frames: &[], events: e, history: &[], source: Source::None, online: false })
    }

    #[test]
    fn windows_are_weighed_by_their_frames() {
        let e = [
            // 100 frames: graphics 10 prepared, 9 sent; waits 1, 2, 3, 4; compute 6, 6; waits 0, 0, 7, 0;
            // setup 0.5, 0.1, fetch 0.5, settles 0.4.
            rec(1, 100, [pack_u16x4(100, 90, 60, 60), pack_u16x4(10, 20, 30, 40), pack_u16x4(0, 0, 70, 0), pack_u16x4(5, 1, 5, 4)]),
            // 300 frames: graphics 14 sent, no waits; compute 2 sent.
            rec(2, 300, [pack_u16x4(140, 140, 20, 20), 0, 0, 0]),
        ];
        let v = view(&e);
        assert_eq!(v.len(), 1);
        // Graphics sent (9·100 + 14·300) / 400 = 12.75; waits 10.5·100 / 400 = 2.625.
        assert!(v[0].title.contains("graphics 12.8 submissions sent, 2.6 waits for compute"), "{}", v[0].title);
        // Compute sent (6·100 + 2·300) / 400 = 3.0; waits (7 + 0.1 + 0.5)·100 / 400 = 1.9.
        assert!(v[0].title.contains("compute 3.0 sent, 1.9 waits for graphics"), "{}", v[0].title);
        assert!(v[0].what.contains("Over 400 frames in 2 windows"), "{}", v[0].what);
        assert_eq!(v[0].severity, Severity::Info);
        assert_eq!(v[0].key, "speed:queue_handoffs");
    }

    #[test]
    fn nothing_says_nothing() {
        assert!(view(&[]).is_empty());
        assert!(view(&[rec(1, 0, [pack_u16x4(100, 90, 60, 60), 0, 0, 0])]).is_empty());
    }
}
