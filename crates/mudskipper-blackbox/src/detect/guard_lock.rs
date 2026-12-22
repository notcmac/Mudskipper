//! The guards' lock under streaming (lows team, lane rw-guardlock,
//! 2026-12-21): events `guard_lock` (425) and `guard_lock_paths` (426), with
//! each frame-rate line, switches `MUD_GUARD_WRITTEN_SHARED`,
//! `MUD_GUARD_COMMIT_SHARED` and `MUD_GUARD_VIEW_HOLD` (the GPU crate's
//! `watch::guardlock`).
//!
//! The lock lets no new reader in while a writer waits: every taking alone
//! (a commit, an unmapping, ...) queues the title's write faults behind it.
//! In the streaming drive of 2026-12-21 (play-1797820175) the faults waited
//! 30.47 ms a frame for it in the worst seconds.

use super::{Severity, Verdict, View};
use crate::payload::{unpack_u16x4, unpack_u32x2};
use crate::schema::{EventKind, EventRec};

/// What the stretches came to a frame, frames weighted: takings alone, µs
/// held alone, faults' wait µs, view ranges' wait µs, takings alone by
/// written pages, commits, unmappings, others; and over the run the longest
/// wait µs and hold µs.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Sums {
    frames: f64,
    alone: f64,
    held_us: f64,
    fault_us: f64,
    view_us: f64,
    by: [f64; 4],
    wait_most_us: u64,
    hold_most_us: u64,
}

fn sums<'a>(events: impl Iterator<Item = &'a EventRec>) -> Sums {
    let mut s = Sums::default();
    for e in events {
        let f = f64::from(e.aux & FRAMES).max(1.0);
        s.frames += f;
        let [alone, held] = unpack_u32x2(e.p[0]);
        let [fault, view] = unpack_u32x2(e.p[1]);
        let [wait_most, hold_most] = unpack_u32x2(e.p[2]);
        s.alone += alone as f64 / 10.0 * f;
        s.held_us += held as f64 * f;
        s.fault_us += fault as f64 * f;
        s.view_us += view as f64 * f;
        for (b, v) in s.by.iter_mut().zip(unpack_u16x4(e.p[3])) {
            *b += v as f64 / 10.0 * f;
        }
        s.wait_most_us = s.wait_most_us.max(wait_most);
        s.hold_most_us = s.hold_most_us.max(hold_most);
    }
    s
}

impl Sums {
    fn per(&self, v: f64) -> f64 {
        v / self.frames.max(1.0)
    }
}

/// The switches' bits of `aux` (0x0800 the retired `MUD_GUARD_UNMAP_SHARED`'s,
/// set in recordings made before 2026-12-21).
const SWITCHES: u16 = 0x7800;
/// The frames of `aux` (the low 11 bits; 12 before 0x0800 was a switch's,
/// which a line of 2048 frames or more set too).
const FRAMES: u16 = 0x07ff;

/// One verdict: the faults' wait for the lock a frame, who took it alone, the
/// longest wait; each way when an A/B changed the switches.
pub fn guard_lock(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::GuardLock).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else {
        return Vec::new();
    };
    let all = sums(events.iter().copied());
    let on = sums(events.iter().copied().filter(|e| e.aux & SWITCHES != 0));
    let off = sums(events.iter().copied().filter(|e| e.aux & SWITCHES == 0));
    let paths: Vec<&EventRec> = view.events_of(EventKind::GuardLockPaths).collect();
    let faults_most = paths
        .iter()
        .map(|e| unpack_u32x2(e.p[3])[0])
        .max()
        .unwrap_or(0);
    let yields: u64 = paths
        .iter()
        .map(|e| unpack_u32x2(e.p[2])[1] * u64::from(e.aux & FRAMES))
        .sum::<u64>()
        / 10;
    let fault_ms = all.per(all.fault_us) / 1000.0;
    let worse =
        on.frames > 0.0 && off.frames > 0.0 && on.per(on.fault_us) > off.per(off.fault_us) + 500.0;
    let severity = if worse || fault_ms >= 5.0 {
        Severity::Warning
    } else {
        Severity::Info
    };
    let mut v = Verdict::new(
        severity,
        format!(
            "the guards' lock: the title's write faults waited {fault_ms:.2} ms a frame for it, the longest wait {:.1} ms; taken alone {:.1} times a frame",
            all.wait_most_us as f64 / 1000.0,
            all.per(all.alone),
        ),
    );
    let ab = if on.frames > 0.0 && off.frames > 0.0 {
        format!(
            "; with the lane's switches ({:.0} frames) the faults waited {:.2} ms a frame and it was taken alone {:.1} times, without ({:.0} frames) {:.2} ms and {:.1}",
            on.frames,
            on.per(on.fault_us) / 1000.0,
            on.per(on.alone),
            off.frames,
            off.per(off.fault_us) / 1000.0,
            off.per(off.alone),
        )
    } else if on.frames > 0.0 {
        "; the lane's switches on throughout".into()
    } else {
        "; the lane's switches off throughout".into()
    };
    v.what = format!(
        "Over {:.0} frames, a frame: taken alone {:.1} times (by DirectStorage's written pages {:.1}, commits and mappings {:.1}, unmappings {:.1}, others {:.1}), held alone {:.2} ms; \
         the faults waited {fault_ms:.2} ms, the view ranges {:.2} ms; the longest wait {:.1} ms, the longest hold alone {:.1} ms; at most {faults_most} faults waiting at once; \
         {yields} holds of the view jobs let go to a waiting writer{ab}.",
        all.frames,
        all.per(all.alone),
        all.per(all.by[0]),
        all.per(all.by[1]),
        all.per(all.by[2]),
        all.per(all.by[3]),
        all.per(all.held_us) / 1000.0,
        all.per(all.view_us) / 1000.0,
        all.wait_most_us as f64 / 1000.0,
        all.hold_most_us as f64 / 1000.0,
    );
    v.cause = "a reader-writer lock that lets no new reader in while a writer waits: each taking alone holds the faults (readers) behind it and behind every reader it waits for".into();
    if off.frames > 0.0 && on.frames == 0.0 && fault_ms >= 1.0 {
        v.next.push(
            "A/B the guard lock's switches (MUD_AB=45,MUD_GUARD_COMMIT_SHARED,MUD_GUARD_VIEW_HOLD; MUD_GUARD_WRITTEN_SHARED too with MUD_STREAM_NOTICE=0): by the faults' wait and the 1% lows"
                .into(),
        );
    }
    if worse {
        v.next.push("the switches' frames had the faults wait longer: look at the holds let go to writers and the view ranges' waits (crates/mudskipper-gpu/src/watch/guardlock.rs)".into());
    }
    v.confidence = 0.7;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.key = "guard_lock".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::payload::{pack_u16x4, pack_u32x2};

    fn ev(frame: u32, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec {
            kind: EventKind::GuardLock as u16,
            frame,
            aux,
            p,
            ..EventRec::default()
        }
    }

    #[test]
    fn the_sums_weigh_each_stretch_by_its_frames() {
        let a = ev(
            10,
            60,
            [
                pack_u32x2(120, 3000),
                pack_u32x2(30_470, 200),
                pack_u32x2(9_000, 2_000),
                pack_u16x4(0, 30, 50, 40),
            ],
        );
        let b = ev(
            70,
            20 | 0x4000,
            [
                pack_u32x2(40, 1000),
                pack_u32x2(1_000, 100),
                pack_u32x2(3_000, 500),
                pack_u16x4(0, 0, 30, 10),
            ],
        );
        let s = sums([&a, &b].into_iter());
        assert_eq!(s.frames, 80.0);
        assert!((s.per(s.fault_us) - (30_470.0 * 60.0 + 1_000.0 * 20.0) / 80.0).abs() < 1e-6);
        assert!((s.per(s.alone) - (12.0 * 60.0 + 4.0 * 20.0) / 80.0).abs() < 1e-9);
        assert_eq!((s.wait_most_us, s.hold_most_us), (9_000, 2_000));
        let on = sums([&a, &b].into_iter().filter(|e| e.aux & SWITCHES != 0));
        assert_eq!(on.frames, 20.0);
    }

    #[test]
    fn the_unmap_switch_bit_is_a_switch_and_no_frames() {
        let c = ev(90, 30 | 0x0800, [0; 4]);
        let on = sums([&c].into_iter().filter(|e| e.aux & SWITCHES != 0));
        assert_eq!(on.frames, 30.0);
    }
}
