//! Lane rw-churn (2026-12-20): the churn of the blocks of textures (event
//! `texture_churn`, 330, always on) and the two fixes behind switches
//! (event `churn_fixes`, 331: `MUD_DRAIN_YIELD`, `MUD_CARD_CACHE_UNPIN`).
//!
//! Why: in the packing drive of 2026-12-20 (play-1797807221) 106,753 MB of
//! texture pieces were placed in 7.5 minutes against 3-6 GB of live
//! textures. This detector splits what was placed: moves of the repacking,
//! copies made again soon after we let them go (the texture bounce: what a
//! longer keep would have saved), and the rest, new streaming; and says what
//! the card cache took back (placements saved) and dropped.

use super::{Severity, Verdict, View};
use crate::payload::unpack_u32x2;
use crate::schema::{EventKind, EventRec};

/// The share of placed bytes (moves left out) made again soon after a
/// let-go from which [`texture_churn`] warns.
pub const BOUNCE_WARN: f64 = 0.2;
/// Placed bytes under which [`texture_churn`] never warns.
pub const PLACED_LEAST: u64 = 1 << 30;

/// One verdict over the session: the bytes placed and their split.
pub fn texture_churn(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::TextureChurn).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else { return Vec::new() };
    let kib = |v: u64| unpack_u32x2(v).map(|k| k << 10);
    let mut sum = [0u64; 8];
    let mut worst: Option<&EventRec> = None;
    let mut blocks = 0u64;
    for e in &events {
        let [moved, taken] = kib(e.p[1]);
        let [kept, dropped] = kib(e.p[2]);
        let [returned, again] = kib(e.p[3]);
        for (s, v) in sum.iter_mut().zip([e.p[0], moved, taken, kept, dropped, returned, again]) {
            *s += v;
        }
        blocks += u64::from(e.aux);
        if worst.is_none_or(|w| e.p[0] > w.p[0]) {
            worst = Some(e);
        }
    }
    let [placed, moved, taken, kept, dropped, returned, again, _] = sum;
    let mb = |b: u64| b >> 20;
    let streamed = placed.saturating_sub(moved);
    let bounce = returned + again;
    let fresh = streamed.saturating_sub(bounce);
    let share = if streamed == 0 { 0.0 } else { bounce as f64 / streamed as f64 };
    let secs = events.len().max(1) as u64;
    let severity = if placed >= PLACED_LEAST && share >= BOUNCE_WARN { Severity::Warning } else { Severity::Info };
    let mut v = Verdict::new(
        severity,
        format!(
            "texture pieces placed: {} MB in {secs} s ({} MB/s); made again soon after a let-go {} MB ({:.0} %)",
            mb(placed),
            mb(placed / secs),
            mb(bounce),
            share * 100.0
        ),
    );
    v.what = format!(
        "Of {} MB placed: moved by the repacking {} MB; copies filled again with the levels a copy the card cache dropped \
         held {} MB; other copies made again soon after their let-go (replaced within 10 s, the sweep's and the stale-copy \
         look's within 30 s, follow's) {} MB; the rest, new streaming, {} MB. The card cache was given {} MB by the pager, \
         took back {} MB (placements saved) and dropped {} MB. {blocks} blocks of textures made; the busiest second placed \
         {} MB.",
        mb(placed),
        mb(moved),
        mb(returned),
        mb(again),
        mb(fresh),
        mb(kept),
        mb(taken),
        mb(dropped),
        mb(worst.map_or(0, |w| w.p[0]))
    );
    v.cause = if returned >= again && returned > 0 {
        "the largest bounce: the card cache drops copies for room whose same levels the pager brings back; a longer-lived \
         store would have saved those placements"
            .into()
    } else if again > 0 {
        "the largest bounce: copies our sweeps let go (replaced at their address, the stale-copy look, the sweep) made again \
         soon after"
            .into()
    } else {
        "the placements are new streaming: the title's pager streams levels out and in".into()
    };
    v.confidence = 0.7;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.next.push("the log's lines \"CARD CACHE\" (dropped copies filled again, by age) and \"copies replaced at their address\"".into());
    v.key = "memory:texture_churn".into();
    vec![v]
}

/// One verdict while `MUD_DRAIN_YIELD` or `MUD_CARD_CACHE_UNPIN` was on:
/// what each did.
pub fn churn_fixes(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::ChurnFixes).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else { return Vec::new() };
    let mut s = [0u64; 5];
    let mut aux = 0u16;
    for e in &events {
        let [copies, kib] = unpack_u32x2(e.p[3]);
        for (t, v) in s.iter_mut().zip([e.p[0], e.p[1], e.p[2], copies, kib << 10]) {
            *t += v;
        }
        aux |= e.aux;
    }
    let mb = |b: u64| b >> 20;
    let on = |bit: u16| if aux & bit != 0 { "on" } else { "off" };
    let mut v = Verdict::new(
        Severity::Info,
        format!(
            "churn fixes: {} blocks being emptied took {} MB of new pieces before a block was made; {} copies the card cache \
             dropped ({} MB) let go by their slots",
            s[0],
            mb(s[1]),
            s[3],
            mb(s[4])
        ),
    );
    v.what = format!(
        "MUD_DRAIN_YIELD {}: {} blocks being emptied took new pieces again ({} MB), {} blocks not kept from new pieces in a \
         burst; MUD_CARD_CACHE_UNPIN {}: {} dropped copies noted as old copies ({} MB), over {} seconds.",
        on(1),
        s[0],
        mb(s[1]),
        s[2],
        on(2),
        s[3],
        mb(s[4]),
        events.len()
    );
    v.cause = "the switches did what they say; judge them by pool_pinners, blocks_per_second and the VRAM peak".into();
    v.confidence = 0.9;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.key = "memory:churn_fixes".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;
    use crate::payload::pack_u32x2;

    const MB: u64 = 1 << 20;
    const K: u64 = 1 << 10;

    fn ev(kind: EventKind, frame: u32, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id: u64::from(frame), us: u64::from(frame) * 16_000, frame, kind: kind as u16, aux, p, ..Default::default() }
    }

    fn run(f: fn(&View<'_>) -> Vec<Verdict>, e: &[EventRec]) -> Vec<Verdict> {
        f(&View { frames: &[], events: e, history: &[], source: Source::None, online: false })
    }

    /// The packing drive's rate: 240 MB/s placed, a fifth of it bounce.
    #[test]
    fn the_placed_bytes_are_split_and_a_large_bounce_warns() {
        let second = |f| {
            ev(EventKind::TextureChurn, f, 1, [240 * MB, pack_u32x2(16 * K, 13 * K), pack_u32x2(100 * K, 85 * K), pack_u32x2(30 * K, 30 * K)])
        };
        let e: Vec<EventRec> = (0..10).map(|i| second(i * 60)).collect();
        let v = run(texture_churn, &e);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].title, "texture pieces placed: 2400 MB in 10 s (240 MB/s); made again soon after a let-go 600 MB (27 %)");
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].what.contains("moved by the repacking 160 MB"), "{}", v[0].what);
        assert!(v[0].what.contains("new streaming, 1640 MB"), "{}", v[0].what);
        assert!(v[0].what.contains("took back 130 MB") && v[0].what.contains("dropped 850 MB"), "{}", v[0].what);
        assert!(v[0].cause.contains("card cache"), "{}", v[0].cause);
        assert!(run(texture_churn, &[]).is_empty());
    }

    #[test]
    fn new_streaming_alone_is_info() {
        let e = [ev(EventKind::TextureChurn, 60, 0, [2048 * MB, 0, 0, pack_u32x2(0, 10 * K)])];
        let v = run(texture_churn, &e);
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].cause.contains("sweeps let go"), "{}", v[0].cause);
    }

    #[test]
    fn the_fixes_are_summed() {
        let e = [
            ev(EventKind::ChurnFixes, 60, 1, [3, 6 * MB, 2, 0]),
            ev(EventKind::ChurnFixes, 120, 3, [1, 2 * MB, 0, pack_u32x2(10, 20 * K)]),
        ];
        let v = run(churn_fixes, &e);
        assert_eq!(
            v[0].title,
            "churn fixes: 4 blocks being emptied took 8 MB of new pieces before a block was made; 10 copies the card cache dropped (20 MB) let go by their slots"
        );
        assert!(v[0].what.contains("MUD_DRAIN_YIELD on") && v[0].what.contains("MUD_CARD_CACHE_UNPIN on"), "{}", v[0].what);
        assert!(v[0].what.contains("2 blocks not kept from new pieces in a burst"), "{}", v[0].what);
        assert!(run(churn_fixes, &[]).is_empty());
    }
}
