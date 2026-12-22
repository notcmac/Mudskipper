//! Lane rw-resident (2026-12-20): the share of hitches that came from new
//! memory being made resident (`MakeResident`) on the frame's threads, and
//! the share that only had it beside them on other threads (event
//! `resident_frame`), with what was let go and asked for again soon after
//! (event `resident_thrash`).
//!
//! Why: the user's city drive of 2026-12-20 (recording 171719) had 201
//! hitches; the quarter second around 158 of them had some `MakeResident`,
//! but 93 % of it (2,369 of 2,543 ms) on other threads (the ripener, the
//! ready pools, the texture pass), and only 5 hitches had 5 ms or more of it
//! on a list's or the submitting thread. The detector tells the two apart.

use super::{Severity, Verdict, View, hitch};
use crate::payload::unpack_u32x2;
use crate::schema::{EventKind, EventRec};

/// `MakeResident` on the frame's threads (µs) from which a hitch is counted
/// as residency's.
pub const ON_PATH_US: u64 = 5_000;
/// The same on other threads from which a hitch is counted as beside it.
pub const BESIDE_US: u64 = 5_000;
/// Frames before a hitch (and the hitch's own) whose frame-thread residency
/// counts toward it.
pub const ON_PATH_FRAMES: u64 = 2;
/// Frames before a hitch whose other threads' residency counts (about a
/// quarter second, as the recording's HITCH line).
pub const BESIDE_FRAMES: u64 = 12;
/// The share of hitches from residency from which the verdict warns.
pub const WARN_SHARE: f64 = 0.25;

/// Residency µs by frame: (frame, the frame's threads, others, enqueued
/// calls).
fn by_frame(events: &[&EventRec]) -> Vec<(u64, u64, u64, u64)> {
    let mut v: Vec<(u64, u64, u64, u64)> = events
        .iter()
        .map(|e| {
            let [_, list] = unpack_u32x2(e.p[0]);
            let [_, submit] = unpack_u32x2(e.p[1]);
            let [_, other] = unpack_u32x2(e.p[2]);
            let [enq, _] = unpack_u32x2(e.p[3]);
            (u64::from(e.frame), list + submit, other, enq)
        })
        .collect();
    v.sort_unstable_by_key(|r| r.0);
    v
}

/// The sum of `pick` over the rows of frames `from..=to`.
fn sum(rows: &[(u64, u64, u64, u64)], from: u64, to: u64, pick: impl Fn(&(u64, u64, u64, u64)) -> u64) -> u64 {
    let start = rows.partition_point(|r| r.0 < from);
    rows[start..].iter().take_while(|r| r.0 <= to).map(pick).sum()
}

/// One verdict where new memory was made resident: the hitches whose frame
/// threads waited 5 ms or more for it (the share of all hitches), those
/// with as much only on other threads, the totals by kind of thread, and
/// what was let go and made again within 5 s.
pub fn residency_hitches(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::ResidentFrame).collect();
    let thrash: Vec<&EventRec> = view.events_of(EventKind::ResidentThrash).collect();
    if events.is_empty() && thrash.is_empty() {
        return Vec::new();
    }
    let rows = by_frame(&events);
    let hitches = hitch::find(view.frames);
    let (mut on_path, mut beside) = (0usize, 0usize);
    for &(i, _) in &hitches {
        let f = view.frames[i].frame();
        if sum(&rows, f.saturating_sub(ON_PATH_FRAMES), f, |r| r.1) >= ON_PATH_US {
            on_path += 1;
        } else if sum(&rows, f.saturating_sub(BESIDE_FRAMES), f, |r| r.2) >= BESIDE_US {
            beside += 1;
        }
    }
    let total = |k: usize| -> (u64, u64) {
        events.iter().map(|e| unpack_u32x2(e.p[k])).fold((0, 0), |a, [n, us]| (a.0 + n, a.1 + us))
    };
    let (list, submit, other, enq) = (total(0), total(1), total(2), total(3));
    let ms = |us: u64| us as f64 / 1000.0;
    let n = hitches.len();
    let share = if n == 0 { 0.0 } else { on_path as f64 / n as f64 };
    let severity = if n >= 5 && share >= WARN_SHARE { Severity::Warning } else { Severity::Info };
    let mut v = Verdict::new(
        severity,
        format!(
            "{on_path} of {n} hitches from MakeResident on the frame's threads ({:.0} %), {beside} more with it only on other threads",
            share * 100.0
        ),
    );
    let t = |k: usize, high: bool| -> u64 {
        thrash.iter().map(|e| unpack_u32x2(e.p[k])[usize::from(high)]).sum()
    };
    v.what = format!(
        "MakeResident waited for: list threads {} times {:.1} ms, the submitting thread {} times {:.1} ms, other threads {} times \
         {:.1} ms; handed to EnqueueMakeResident {} times (MUD_RESIDENT_ENQUEUE). Let go and made again within 5 s: copies by the \
         sweep or the order's drain {} ({} MB), by the stale-copy look {} ({} MB); blocks of textures {}, staging blocks {}; \
         blocks of textures taken back from the shelf {} (MUD_POOL_SHELF).",
        list.0,
        ms(list.1),
        submit.0,
        ms(submit.1),
        other.0,
        ms(other.1),
        enq.0,
        t(0, false),
        t(0, true) >> 10,
        t(1, false),
        t(1, true) >> 10,
        t(2, false),
        t(2, true),
        t(3, false),
    );
    v.cause = if severity == Severity::Warning {
        "new memory made on a list's or the submitting thread: the frame waits for the system to page it in".into()
    } else {
        "MakeResident runs mostly off the frame's threads; hitches beside it share a streaming burst with it (uploads, the title \
         late), not its wait"
            .into()
    };
    v.confidence = 0.6;
    if let (Some(a), Some(b)) = (events.first().or(thrash.first()), events.last().or(thrash.last())) {
        v.frames = (u64::from(a.frame), u64::from(b.frame));
        v.us = (a.us, b.us);
    }
    v.next.push("a user drive with MUD_AB naming MUD_RESIDENT_ENQUEUE, then MUD_POOL_SHELF: compare the hitches a minute by phase".into());
    v.next.push("thrash in copies: MUD_SWEEP_KEEP_RECENT=1; in staging blocks: MUD_STAGE_SHELF=1".into());
    v.key = "memory:residency_hitches".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;
    use crate::payload::pack_u32x2;
    use crate::schema::{Col, FrameRec};

    fn frame(n: u64, ms: u64) -> FrameRec {
        let mut f = FrameRec::ZERO;
        f.set(Col::Frame, n);
        f.set(Col::FrameUs, ms * 1000);
        f
    }

    fn ev(kind: EventKind, frame: u32, p: [u64; 4]) -> EventRec {
        EventRec { id: u64::from(frame), us: u64::from(frame) * 16_000, frame, kind: kind as u16, p, ..Default::default() }
    }

    #[test]
    fn hitches_on_the_path_and_beside() {
        // 100 frames of 16 ms, hitches of 80 ms at 40, 60 and 80.
        let frames: Vec<FrameRec> = (1..=100).map(|n| frame(n, if [40, 60, 80].contains(&n) { 80 } else { 16 })).collect();
        let e = [
            // On a list's thread the frame before hitch 40: on the path.
            ev(EventKind::ResidentFrame, 39, [pack_u32x2(2, 6_000), 0, 0, 0]),
            // Only on other threads ten frames before hitch 60: beside.
            ev(EventKind::ResidentFrame, 50, [0, 0, pack_u32x2(3, 9_000), 0]),
            // Too little, and too early for hitch 80.
            ev(EventKind::ResidentFrame, 79, [0, pack_u32x2(1, 1_000), 0, pack_u32x2(4, 20)]),
            ev(EventKind::ResidentFrame, 20, [pack_u32x2(1, 9_000), 0, 0, 0]),
            ev(EventKind::ResidentThrash, 90, [pack_u32x2(10, 4096), pack_u32x2(5, 2048), pack_u32x2(2, 1), pack_u32x2(3, 4)]),
        ];
        let v = residency_hitches(&View { frames: &frames, events: &e, history: &[], source: Source::None, online: false });
        assert_eq!(v.len(), 1);
        assert!(v[0].title.starts_with("1 of 3 hitches from MakeResident"), "{}", v[0].title);
        assert!(v[0].title.contains("1 more with it only on other threads"), "{}", v[0].title);
        assert_eq!(v[0].severity, Severity::Info, "under 5 hitches");
        assert!(v[0].what.contains("list threads 3 times 15.0 ms"), "{}", v[0].what);
        assert!(v[0].what.contains("EnqueueMakeResident 4 times"), "{}", v[0].what);
        assert!(v[0].what.contains("sweep or the order's drain 10 (4 MB)"), "{}", v[0].what);
        assert!(v[0].what.contains("blocks of textures 2, staging blocks 1"), "{}", v[0].what);
        let none = residency_hitches(&View { frames: &frames, events: &[], history: &[], source: Source::None, online: false });
        assert!(none.is_empty());
    }

    #[test]
    fn many_hitches_from_residency_warn() {
        let frames: Vec<FrameRec> = (1..=200).map(|n| frame(n, if n % 20 == 0 { 90 } else { 16 })).collect();
        let e: Vec<EventRec> =
            (1..=10).map(|k| ev(EventKind::ResidentFrame, k * 20 - 1, [pack_u32x2(1, 20_000), 0, 0, 0])).collect();
        let v = residency_hitches(&View { frames: &frames, events: &e, history: &[], source: Source::None, online: false });
        assert_eq!(v[0].severity, Severity::Warning, "{}", v[0].title);
        assert!(v[0].title.starts_with("10 of 10 hitches"), "{}", v[0].title);
    }
}
