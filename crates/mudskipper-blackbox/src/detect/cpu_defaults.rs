//! Lane D08-A (swarm 6, 2026-12-22): verdicts on the title CPU trio our
//! NVIDIA engine runs on by default (`MUD_FENCE_WAIT`, `MUD_CLWB_SKIP`,
//! `MUD_CLZERO_FAST`) and on the RT phase's priority raise (part B,
//! `MUD_PHASE_BOOST`). Each stays off until the city route proves it; these
//! say whether a run with it on was safe and what it bought.
//!
//! - `fence_sleep` (569), from events 686 and 689 (sides) and 545 (the
//!   busiest title thread's fence µs): a sleep that missed its wake costs
//!   up to the 25 ms net, a hitch by the goal's rule.
//! - `title_cpu_skips` (570), from 687 and 689: the write-back skip placed
//!   by exactly one owner, the fast clear taken often enough to matter.
//! - `phase_boost` (571), from 688, 689, 544 (the chain) and the frames'
//!   `line_work_us`: the raise works, costs our line nothing, and pays.
//!
//! Sides: the frames between consecutive 689 events carry that event's
//! `on` bits.

use super::{Severity, Verdict, View};
use crate::payload::{unpack_u16x4, unpack_u32x2};
use crate::schema::{Col, EventKind, EventRec};

/// A missed wake in more than this many of 1,000 sleeps is a problem.
pub const MISSED_PER_K: u64 = 1;
/// Timed-out sleeps above this share (%) warn: the 25 ms net does the work.
pub const TIMED_OUT_PCT: f64 = 1.0;
/// A frame this long (µs) with a missed wake in its second is a problem.
pub const HITCH_US: u64 = 50_000;
/// Fewer fast clears a frame than this with the switch on: it does little.
pub const CLEARS_A_FRAME_LEAST: f64 = 300.0;
/// The line's work a frame up by this much (ms) on the raise's side warns.
pub const LINE_UP_MS: f64 = 0.3;
/// The chain down by this much (ms) on the raise's side: it pays.
pub const CHAIN_PAYS_MS: f64 = 0.5;

/// Event 689's bits.
const BIT_FENCE: u32 = 0;
const BIT_CLWB: u32 = 1;
const BIT_CLZERO: u32 = 3;
const BIT_PHASE_BOOST: u32 = 5;

/// The cited events' ids: the first eight.
fn cite(v: &mut Verdict, events: &[&EventRec]) {
    if let (Some(first), Some(last)) = (events.first(), events.last()) {
        v.frames = (u64::from(first.frame), u64::from(last.frame));
        v.us = (first.us, last.us);
    }
    v.events = events.iter().take(8).map(|e| e.id).collect();
}

/// The sides: (from frame, `on` bits) of each 689, by frame.
fn sides(view: &View<'_>) -> Vec<(u64, u32)> {
    let mut s: Vec<(u64, u32)> = view
        .events_of(EventKind::CpuSwitches)
        .map(|e| (u64::from(e.frame), e.p[0] as u32))
        .collect();
    s.sort_by_key(|x| x.0);
    s
}

/// The `on` bits at `frame` (`None` before the first 689).
fn side_at(sides: &[(u64, u32)], frame: u64) -> Option<u32> {
    let i = sides.partition_point(|(f, _)| *f <= frame);
    i.checked_sub(1).map(|i| sides[i].1)
}

/// Whether `bit` was on at `frame`; without any 689, `default`.
fn on_at(sides: &[(u64, u32)], frame: u64, bit: u32, default: bool) -> bool {
    if sides.is_empty() {
        return default;
    }
    side_at(sides, frame).is_some_and(|w| w >> bit & 1 != 0)
}

/// Means of `value` over `items` split by the side of `bit`: (on, off,
/// counts on, off).
fn by_side<T>(
    items: impl Iterator<Item = (u64, T)>,
    sides: &[(u64, u32)],
    bit: u32,
    value: impl Fn(&T) -> f64,
) -> (f64, f64, u64, u64) {
    let (mut sum, mut n) = ([0.0f64; 2], [0u64; 2]);
    for (frame, item) in items {
        let Some(w) = side_at(sides, frame) else {
            continue;
        };
        let i = usize::from(w >> bit & 1 == 0);
        sum[i] += value(&item);
        n[i] += 1;
    }
    let mean = |i: usize| if n[i] > 0 { sum[i] / n[i] as f64 } else { 0.0 };
    (mean(0), mean(1), n[0], n[1])
}

/// `fence_sleep` (569).
pub fn fence_sleep(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::FenceWait).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else {
        return Vec::new();
    };
    let mut t = [0u64; 8]; // calls, quick, spun, woke, timed out, missed, µs asleep, wakes
    let mut hitch_missed = 0u64;
    let mut prev_frame = 0u64;
    for e in &events {
        let fields = [
            unpack_u32x2(e.p[0]),
            unpack_u32x2(e.p[1]),
            unpack_u32x2(e.p[2]),
            unpack_u32x2(e.p[3]),
        ];
        for (i, v) in fields.iter().flatten().enumerate() {
            t[i] += v;
        }
        let missed = fields[2][1];
        let frame = u64::from(e.frame);
        if missed > 0 {
            let long = view
                .frames
                .iter()
                .filter(|f| (prev_frame + 1..=frame).contains(&f.get(Col::Frame)))
                .any(|f| f.get(Col::FrameUs) >= HITCH_US);
            if long {
                hitch_missed += missed;
            }
        }
        prev_frame = frame;
    }
    let [
        calls,
        quick,
        spun,
        woke,
        timed_out,
        missed,
        asleep_us,
        wakes,
    ] = t;
    let slept = woke + timed_out + missed;
    let frames = u64::from(last.frame.saturating_sub(first.frame)).max(1);
    let timed_pct = if slept > 0 {
        timed_out as f64 * 100.0 / slept as f64
    } else {
        0.0
    };
    let severity = if missed * 1000 > slept * MISSED_PER_K || hitch_missed > 0 {
        Severity::Problem
    } else if timed_pct > TIMED_OUT_PCT {
        Severity::Warning
    } else {
        Severity::Info
    };
    let sides = sides(view);
    let split = by_side(
        view.events_of(EventKind::TitleSplitMore)
            .map(|e| (u64::from(e.frame), unpack_u32x2(e.p[0])[0])),
        &sides,
        BIT_FENCE,
        |us| *us as f64 / 1e3,
    );
    let mut v = Verdict::new(
        severity,
        format!(
            "Title fence wait as a sleep (MUD_FENCE_WAIT): {calls} calls, {quick} reached at once, {spun} ended in the spin, {slept} slept \
             ({woke} woken, {timed_out} timed out ({timed_pct:.2}%), {missed} missed wakes, {hitch_missed} of them in a second with a frame of \
             50 ms or more); {wakes} wakes; {:.2} ms asleep a frame{}",
            asleep_us as f64 / 1e3 / frames as f64,
            if split.2 > 0 && split.3 > 0 {
                format!(
                    "; the busiest title thread's fence ms {:.2} on against {:.2} off",
                    split.0, split.1
                )
            } else {
                String::new()
            }
        ),
    );
    v.what = "Our NVIDIA engine sleeps the title's GPU fence wait on by default; ours redirects its two sleeps into a 20 µs spin and \
              a WaitOnAddress the fence's stores wake, with a 25 ms net. A wake the store never gave sleeps the whole net: a hitch."
        .into();
    v.cause = match severity {
        Severity::Problem => "stores that woke nobody: a store path without its wake (crate::fence::set, queue::Written)".into(),
        Severity::Warning => "the 25 ms net ends too many sleeps: the wakes come late or not at all".into(),
        _ => "every sleep woken by its store".into(),
    };
    if severity != Severity::Info {
        v.next.push("keep MUD_FENCE_WAIT off; try MUD_FENCE_SPIN_US higher, and find the store without a wake".into());
    } else {
        v.next.push("Phase 6: the trio's MUD_AB group (MUD_FENCE_WAIT+MUD_CLWB_SKIP+MUD_CLZERO_FAST) on the city route".into());
    }
    v.confidence = 0.75;
    cite(&mut v, &events);
    v.key = "cpu:fence_sleep".into();
    vec![v]
}

/// `title_cpu_skips` (570).
pub fn title_cpu_skips(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::TitleCpuSkips).collect();
    if events.is_empty() {
        return Vec::new();
    }
    let sides = sides(view);
    let (mut r0, mut others, mut bytes, mut clears) = (0u64, 0u64, 0u64, 0u64);
    let (mut frames, mut clear_frames) = (0u64, 0u64);
    let (mut placed, mut owners, mut variant, mut left) = (0u64, 0u64, 0u64, 0u64);
    for e in &events {
        let [a, b] = unpack_u32x2(e.p[0]);
        let c = unpack_u32x2(e.p[2])[0];
        let [p, o, var, l] = unpack_u16x4(e.p[3]);
        (r0, others, bytes, clears) = (r0 + a, others + b, bytes + e.p[1], clears + c);
        (placed, owners, variant, left) = (placed | p, owners | o, variant.max(var), left | l);
        let f = u64::from(e.aux);
        frames += f;
        if on_at(&sides, u64::from(e.frame), BIT_CLZERO, true) {
            clear_frames += f;
        }
    }
    let clwb_asked = sides.iter().any(|(_, w)| w >> BIT_CLWB & 1 != 0) || placed != 0 || left != 0;
    let feed_owns = owners & 1 != 0;
    let routine0 = placed & 1 != 0;
    let frames_f = frames.max(1) as f64;
    let clears_a_frame = clears as f64 / clear_frames.max(1) as f64;
    let (severity, cause) = if feed_owns && routine0 {
        (
            Severity::Problem,
            "the owner rule broken: the heap feed's hook and the loader's stub both on +0x4e4b670",
        )
    } else if clwb_asked && !routine0 && !feed_owns && left & 1 != 0 {
        (
            Severity::Problem,
            "MUD_CLWB_SKIP asked but +0x4e4b670 placed by neither the loader nor the heap feed's hook (its bytes differ: another hook there, or another build)",
        )
    } else if variant > 0 && clear_frames >= 60 && clears_a_frame < CLEARS_A_FRAME_LEAST {
        (
            Severity::Warning,
            "MUD_CLZERO_FAST on but few clears take ours: contexts off 64 bytes fall back to the title's",
        )
    } else {
        (Severity::Info, "as placed")
    };
    let mut v = Verdict::new(
        severity,
        format!(
            "Title CPU skips: write-backs skipped {:.1} a frame at +0x4e4b670 ({:.1} KB a frame) and {:.1} a frame at the other three; \
             {clears_a_frame:.0} fast context clears a frame (variant {variant}); routines placed at load {placed:#06b}, asked but not placed \
             {left:#06b}, owners {}{}",
            r0 as f64 / frames_f,
            bytes as f64 / 1024.0 / frames_f,
            others as f64 / frames_f,
            if feed_owns { "heap feed " } else { "" },
            if owners & 2 != 0 { "pager" } else { "" },
        ),
    );
    v.what = "Our NVIDIA engine skips the title's cache write-back of xmem_cache_writeback_range (+0x4e4b670; the PC's caches are \
              coherent) by default. Ours: MUD_CLWB_SKIP takes that one routine (MUD_CLWB_SKIP_ALL the other three too), each with one \
              owner: the heap feed's hook skips inside when it is placed. MUD_CLZERO_FAST clears the title's contexts with one rep stosb."
        .into();
    v.cause = cause.into();
    if severity == Severity::Problem {
        v.next.push("read the log's 'MUD_CLWB_SKIP' lines; keep the switch off until one owner holds the routine".into());
    }
    v.confidence = 0.75;
    cite(&mut v, &events);
    v.key = "cpu:title_cpu_skips".into();
    vec![v]
}

/// `phase_boost` (571).
pub fn phase_boost(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::PhaseBoost).collect();
    let Some(last) = events.last() else {
        return Vec::new();
    };
    let (mut raised, mut seen, mut failed, mut left, mut held_us) = (0u64, 0u64, 0u64, 0u64, 0u64);
    for e in &events {
        let [r, s] = unpack_u32x2(e.p[0]);
        let [f, l] = unpack_u32x2(e.p[1]);
        (raised, seen, failed, left, held_us) =
            (raised + r, seen + s, failed + f, left + l, held_us + e.p[2]);
    }
    let level = last.aux & 0xff;
    let sides = sides(view);
    let line = by_side(
        view.frames
            .iter()
            .map(|f| (f.get(Col::Frame), f.get(Col::LineWorkUs))),
        &sides,
        BIT_PHASE_BOOST,
        |us| *us as f64 / 1e3,
    );
    let chain = by_side(
        view.events_of(EventKind::TitlePhasesMore)
            .map(|e| (u64::from(e.frame), unpack_u32x2(e.p[2])[0])),
        &sides,
        BIT_PHASE_BOOST,
        |us| *us as f64 / 1e3,
    );
    let both = |s: &(f64, f64, u64, u64)| s.2 > 0 && s.3 > 0;
    let line_up = both(&line) && level >= 2 && line.0 - line.1 >= LINE_UP_MS;
    let pays = both(&chain) && chain.1 - chain.0 >= CHAIN_PAYS_MS;
    let left_high = raised > 0 && left * 100 > raised;
    let severity = if failed > 0 || left_high || line_up {
        Severity::Warning
    } else {
        Severity::Info
    };
    let mut title = format!(
        "RT phase raise (MUD_PHASE_BOOST, level {level}): {raised} runs raised of {seen} seen, {failed} failures, {left} restores left to the \
         title, {:.2} ms raised in all",
        held_us as f64 / 1e3
    );
    if both(&line) {
        title += &format!(
            "; our line's work {:.2} ms a frame on against {:.2} off",
            line.0, line.1
        );
    }
    if both(&chain) {
        title += &format!(
            "; the title's chain {:.2} ms on against {:.2} off{}",
            chain.0,
            chain.1,
            if pays { " (pays)" } else { "" }
        );
    }
    let mut v = Verdict::new(severity, title);
    v.what = "Our NVIDIA engine raises the title's RT phase (pid 78) for as long as it runs and restores it after. Ours does the same \
              at the chosen level; at HIGHEST it competes with our line on the same processors."
        .into();
    v.cause = if line_up {
        "our line's work rose on the raise's side: it loses processors to the raised phase; try MUD_PHASE_BOOST=above".into()
    } else if failed > 0 || left_high {
        "SetThreadPriority failed or the title changed the priority meanwhile".into()
    } else if pays {
        "the chain dropped on the raise's side".into()
    } else {
        "no gain seen yet".into()
    };
    v.confidence = 0.6;
    cite(&mut v, &events);
    v.key = "cpu:phase_boost".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;
    use crate::payload::{pack_u16x4, pack_u32x2};
    use crate::schema::FrameRec;

    fn ev(id: u64, frame: u32, kind: EventKind, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec {
            id,
            us: id * 1_000_000,
            frame,
            kind: kind as u16,
            aux,
            p,
            ..Default::default()
        }
    }

    fn view<'a>(frames: &'a [FrameRec], e: &'a [EventRec]) -> View<'a> {
        View {
            frames,
            events: e,
            history: &[],
            source: Source::None,
            online: false,
        }
    }

    fn fence(id: u64, frame: u32, woke: u64, timed_out: u64, missed: u64) -> EventRec {
        ev(
            id,
            frame,
            EventKind::FenceWait,
            3,
            [
                pack_u32x2(woke + timed_out + missed, 0),
                pack_u32x2(0, woke),
                pack_u32x2(timed_out, missed),
                pack_u32x2(5000, woke),
            ],
        )
    }

    #[test]
    fn silent_without_events() {
        assert!(fence_sleep(&view(&[], &[])).is_empty());
        assert!(title_cpu_skips(&view(&[], &[])).is_empty());
        assert!(phase_boost(&view(&[], &[])).is_empty());
    }

    #[test]
    fn missed_wakes_are_a_problem() {
        let e = [fence(1, 60, 998, 0, 2)];
        let v = fence_sleep(&view(&[], &e));
        assert_eq!(v[0].severity, Severity::Problem, "2 of 1,000");
        let e = [fence(1, 60, 995, 5, 0)];
        assert_eq!(
            fence_sleep(&view(&[], &e))[0].severity,
            Severity::Info,
            "0.5% timed out"
        );
        let e = [fence(1, 60, 980, 20, 0)];
        assert_eq!(
            fence_sleep(&view(&[], &e))[0].severity,
            Severity::Warning,
            "2% timed out"
        );
    }

    #[test]
    fn a_missed_wake_in_a_long_frame_is_a_problem() {
        let mut f = FrameRec::ZERO;
        f.set(Col::Frame, 30);
        f.set(Col::FrameUs, 60_000);
        let frames = [f];
        // One missed in 10,000: under the rate, but in a second with a 60 ms frame.
        let e = [fence(1, 60, 9_999, 0, 1)];
        assert_eq!(
            fence_sleep(&view(&frames, &e))[0].severity,
            Severity::Problem
        );
        assert_eq!(fence_sleep(&view(&[], &e))[0].severity, Severity::Info);
    }

    /// `bits`: routines placed, owners, the clear's variant, routines left.
    fn skips(id: u64, frame: u32, frames: u16, r0: u64, clears: u64, bits: [u64; 4]) -> EventRec {
        let [placed, owners, variant, left] = bits;
        ev(
            id,
            frame,
            EventKind::TitleCpuSkips,
            frames,
            [
                pack_u32x2(r0, 0),
                r0 * 4096,
                pack_u32x2(clears, 0),
                pack_u16x4(placed, owners, variant, left),
            ],
        )
    }

    #[test]
    fn the_owner_rule_and_the_clear() {
        // The feed owns +0x4e4b670 and the loader placed it too: broken.
        let e = [skips(1, 60, 60, 100, 0, [1, 1, 0, 0])];
        assert_eq!(
            title_cpu_skips(&view(&[], &e))[0].severity,
            Severity::Problem
        );
        // Asked, placed by neither.
        let e = [skips(1, 60, 60, 0, 0, [0, 0, 0, 1])];
        assert_eq!(
            title_cpu_skips(&view(&[], &e))[0].severity,
            Severity::Problem
        );
        // The clear on, 100 a frame: it does little.
        let e = [skips(1, 60, 60, 0, 6_000, [0, 0, 1, 0])];
        assert_eq!(
            title_cpu_skips(&view(&[], &e))[0].severity,
            Severity::Warning
        );
        // Clean: routine 0 placed, 420 clears a frame.
        let e = [skips(1, 60, 60, 600, 60 * 420, [1, 0, 1, 0])];
        let v = title_cpu_skips(&view(&[], &e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("10.0 a frame"), "{}", v[0].title);
    }

    fn switches(id: u64, frame: u32, on: u32) -> EventRec {
        ev(
            id,
            frame,
            EventKind::CpuSwitches,
            0,
            [u64::from(on), 0, 0, 0],
        )
    }

    fn boost(id: u64, frame: u32, failed: u64, level: u16) -> EventRec {
        ev(
            id,
            frame,
            EventKind::PhaseBoost,
            level | 0x100,
            [pack_u32x2(60, 60), pack_u32x2(failed, 0), 300_000, 0],
        )
    }

    fn chain(id: u64, frame: u32, us: u64) -> EventRec {
        ev(
            id,
            frame,
            EventKind::TitlePhasesMore,
            0,
            [0, 0, pack_u32x2(us, us), 0],
        )
    }

    #[test]
    fn the_raise_warns_on_failures_and_pays_on_the_chain() {
        let e = [boost(1, 60, 2, 2)];
        assert_eq!(phase_boost(&view(&[], &e))[0].severity, Severity::Warning);
        // Two sides: off 10.3 ms, on 9.6 ms of chain.
        let e = [
            switches(1, 0, 0),
            chain(2, 30, 10_300),
            switches(3, 60, 1 << BIT_PHASE_BOOST),
            chain(4, 90, 9_600),
            boost(5, 100, 0, 2),
        ];
        let v = phase_boost(&view(&[], &e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("(pays)"), "{}", v[0].title);
        // The line's work +0.4 ms on the raise's side at highest.
        let frames: Vec<FrameRec> = [(30, 2_000), (90, 2_400)]
            .iter()
            .map(|&(n, us)| {
                let mut f = FrameRec::ZERO;
                f.set(Col::Frame, n);
                f.set(Col::LineWorkUs, us);
                f
            })
            .collect();
        let e = [
            switches(1, 0, 0),
            switches(3, 60, 1 << BIT_PHASE_BOOST),
            boost(5, 100, 0, 2),
        ];
        assert_eq!(
            phase_boost(&view(&frames, &e))[0].severity,
            Severity::Warning
        );
    }

    #[test]
    fn sides_follow_the_switch_events() {
        let s = vec![(10, 1), (20, 0)];
        assert_eq!(side_at(&s, 5), None);
        assert_eq!(side_at(&s, 10), Some(1));
        assert_eq!(side_at(&s, 25), Some(0));
        assert!(on_at(&[], 5, 0, true));
        assert!(on_at(&s, 15, 0, false));
    }
}
