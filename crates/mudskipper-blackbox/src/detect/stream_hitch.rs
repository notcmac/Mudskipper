//! Streaming at hitches (the learning plan's Phase 0, 2026-12-23; detector 897): how many of
//! the run's hitches had the streaming behind, from the CMAC engine's event 897
//! `stream_at_hitch` (hitch, slow and control frames; AMD only) and the minute's event 903
//! `stream_cost_minute`. It gives Gate 0's numbers for the learning library (A) and its
//! PC-layout copy (A2), and `hitch::score` reads the same link.
//!
//! Two links, by Gate 0's definitions:
//! - **weak**: a read finished in the frame took 50 ms or more from its submit, or a waiting
//!   read was 50 ms or more old at the present;
//! - **strong**: the title polled a batch that had not finished for at least
//!   max(16 ms, a third of the frame's excess over typical).

use super::{Severity, Verdict, View, hitch};
use crate::payload::learning::{StreamAtHitch, StreamCostMinute};
use crate::schema::{Col, EventKind, EventRec, FrameRec, flags};

/// A read this late was late (the engine's `storage::LATE_US`).
pub const LATE_US: u64 = 50_000;
/// The strong link's floor, µs.
pub const STRONG_US: u64 = 16_000;

/// The 897 event recorded for `frames[index]`: recorded just after its record (so after its
/// time, before the next record's), carrying its frame number. Matching by time alone would
/// miss it. Pure.
pub(crate) fn of_frame<'a>(
    frames: &[FrameRec],
    index: usize,
    events: &'a [EventRec],
) -> Option<&'a EventRec> {
    let f = frames.get(index)?;
    let start = f.time_us();
    let end = frames.get(index + 1).map_or(u64::MAX, FrameRec::time_us);
    let a = events.partition_point(|e| e.us < start);
    events[a..]
        .iter()
        .take_while(|e| e.us <= end)
        .find(|e| e.kind == EventKind::StreamAtHitch as u16 && u64::from(e.frame) == f.frame())
}

/// How a frame's streaming is linked to it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Link {
    pub weak: bool,
    pub strong: bool,
}

/// The title-polled wait of an event, µs (4 ms steps).
pub(crate) fn polled_us(e: &StreamAtHitch) -> u64 {
    u64::from(e.polled_wait_4ms) * 4_000
}

/// The links of an event for a frame `excess_us` over its typical. Pure.
pub(crate) fn link(e: &StreamAtHitch, excess_us: u64) -> Link {
    Link {
        weak: e.late_finished > 0 || e.oldest_waiting_us >= LATE_US,
        strong: e.polled_wait_4ms > 0 && polled_us(e) >= STRONG_US.max(excess_us / 3),
    }
}

/// Gate 0's numbers for A and A2 (plan §3, Gate 0).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Gate0A {
    /// Hitches (the detector's rule), of them with an 897, weak and strong links.
    pub hitches: u32,
    pub recorded: u32,
    pub weak: u32,
    pub strong: u32,
    /// Control frames and their links.
    pub control_n: u32,
    pub control_weak: u32,
    pub control_strong: u32,
    /// The game frames at or above the 99.9th percentile, and of them linked (a strong link,
    /// or a weak one where weak links lift 2 or more over the controls).
    pub low01_frames: u32,
    pub low01_linked: u32,
    /// The late reads' time ‰ from the 903 events (weighted by their late reads): in the
    /// queue, reading, decoding, rearranging; and the late reads they count.
    pub late_split_permille: [u64; 4],
    pub late_reads: u64,
    /// Minutes in the world (game frames' time) and whether the run is long enough to judge.
    pub minutes: f64,
    pub valid: bool,
    /// Gate 0: A goes ahead; A2 stays in (from 903; its third condition, the buffers detiled
    /// on the CPU whole, is not measured here).
    pub go: bool,
    pub a2: bool,
}

impl Gate0A {
    /// The weak links' lift over the control frames' rate (hitch rate / control rate);
    /// `f64::INFINITY` when the controls had none.
    pub fn lift(&self) -> f64 {
        let hitch = f64::from(self.weak) / f64::from(self.hitches.max(1));
        let control = f64::from(self.control_weak) / f64::from(self.control_n.max(1));
        if control == 0.0 {
            if hitch > 0.0 { f64::INFINITY } else { 0.0 }
        } else {
            hitch / control
        }
    }
}

fn game(f: &FrameRec) -> bool {
    f.get(Col::Flags) & (flags::LOADING | flags::OUR_MENU | flags::GENERATED) == 0
        && f.get(Col::FrameUs) > 0
}

/// Gate 0's numbers over the whole run. Pure.
pub(crate) fn gate0_a(view: &View<'_>) -> Gate0A {
    let frames = view.frames;
    let events = view.events;
    let mut g = Gate0A::default();
    for (index, typical) in hitch::find(frames) {
        g.hitches += 1;
        let Some(e) = of_frame(frames, index, events) else {
            continue;
        };
        g.recorded += 1;
        let l = link(
            &StreamAtHitch::of(e),
            frames[index].get(Col::FrameUs).saturating_sub(typical),
        );
        g.weak += u32::from(l.weak);
        g.strong += u32::from(l.strong);
    }
    for e in view.events_of(EventKind::StreamAtHitch) {
        let s = StreamAtHitch::of(e);
        if s.control {
            let l = link(&s, 0);
            g.control_n += 1;
            g.control_weak += u32::from(l.weak);
            g.control_strong += u32::from(l.strong);
        }
    }
    // The 0.1% low: the slowest 0.1% of the game frames (at least one).
    let mut slowest: Vec<(u64, usize)> = frames
        .iter()
        .enumerate()
        .filter(|(_, f)| game(f))
        .map(|(i, f)| (f.get(Col::FrameUs), i))
        .collect();
    g.minutes = slowest.iter().map(|s| s.0).sum::<u64>() as f64 / 60e6;
    if !slowest.is_empty() {
        slowest.sort_unstable_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        let typical = slowest[slowest.len() / 2].0;
        let k = slowest.len().div_ceil(1000);
        let lifted = g.lift() >= 2.0;
        for &(us, i) in &slowest[..k] {
            g.low01_frames += 1;
            if let Some(e) = of_frame(frames, i, events) {
                let l = link(&StreamAtHitch::of(e), us.saturating_sub(typical));
                g.low01_linked += u32::from(l.strong || (l.weak && lifted));
            }
        }
    }
    let mut weighted = [0u64; 4];
    for e in view.events_of(EventKind::StreamCostMinute) {
        let c = StreamCostMinute::of(e);
        g.late_reads += c.late;
        for (w, p) in weighted.iter_mut().zip([
            c.queue_permille,
            c.read_permille,
            c.decode_permille,
            c.detile_permille,
        ]) {
            *w += p * c.late;
        }
    }
    if g.late_reads > 0 {
        g.late_split_permille = weighted.map(|w| w / g.late_reads);
    }
    g.valid = g.minutes >= 10.0 && g.hitches >= 8;
    let share = |n: u32| f64::from(n) / f64::from(g.hitches.max(1));
    g.go = (g.hitches > 0 && share(g.weak) >= 0.25 && g.lift() >= 2.0)
        || (g.hitches > 0 && share(g.strong) >= 0.10)
        || (g.low01_frames > 0 && g.low01_linked * 2 >= g.low01_frames);
    let [_, _, decode, detile] = g.late_split_permille;
    g.a2 = g.late_reads > 0 && decode + detile >= 300 && detile >= 100;
    g
}

fn pct(n: u32, of: u32) -> f64 {
    f64::from(n) * 100.0 / f64::from(of.max(1))
}

/// The verdict: one, offline (it needs the whole run).
pub fn stream_at_hitch(view: &View<'_>) -> Vec<Verdict> {
    if view.online {
        return Vec::new();
    }
    let recorded = view.events_of(EventKind::StreamAtHitch).count();
    let g = gate0_a(view);
    let cmac = view.meta("engine") == Some("cmac");
    // Event 897 is AMD only: speak of it missing only when event 860 says the card is AMD's,
    // so other cards' reports stay as they were while the learning parts are off.
    let amd = view
        .events_of(EventKind::SubmitShape)
        .any(|e| e.aux & super::submit_shape::AUX_AMD != 0);
    if recorded == 0 {
        if cmac && amd && g.hitches > 0 {
            let mut v = Verdict::new(
                Severity::Info,
                "Streaming at hitches: not measured in this run",
            );
            v.what = format!("{} hitches, no streaming event 897", g.hitches);
            v.cause =
                "the streaming is measured on an AMD card only (and not with CMAC_LOG_STORAGE=0)"
                    .into();
            v.missing.push("event 897 not recorded".into());
            v.key = "stream_at_hitch".into();
            return vec![v];
        }
        return Vec::new();
    }
    let control_rate = pct(g.control_weak, g.control_n);
    // A short run only measures: no warning and no advice until it is long enough to judge.
    let go = g.go && g.valid;
    let mut v = Verdict::new(
        if go {
            Severity::Warning
        } else {
            Severity::Info
        },
        format!(
            "Streaming at hitches: {} of {} hitches ({:.0}%) had a late read",
            g.weak,
            g.hitches,
            pct(g.weak, g.hitches)
        ),
    );
    let [queue, read, decode, detile] = g.late_split_permille;
    v.what = format!(
        "{} hitches ({} with event 897): {} ({:.0}%) with a late read (control frames {:.0}% of {}), {} ({:.0}%) with the \
         title polling a batch for 16 ms or more; the 0.1% low: {} of {} frames linked; late reads {} (their time: queue \
         {:.1}%, reading {:.1}%, decoding {:.1}%, rearranging {:.1}%); {:.1} minutes in the world",
        g.hitches,
        g.recorded,
        g.weak,
        pct(g.weak, g.hitches),
        control_rate,
        g.control_n,
        g.strong,
        pct(g.strong, g.hitches),
        g.low01_linked,
        g.low01_frames,
        g.late_reads,
        queue as f64 / 10.0,
        read as f64 / 10.0,
        decode as f64 / 10.0,
        detile as f64 / 10.0,
        g.minutes
    );
    v.cause = format!(
        "Gate 0 A: {}; A2: {}{}",
        if g.go {
            "go (streaming is a real hitch cause)"
        } else {
            "no go (most hitches are not streaming)"
        },
        if g.a2 {
            format!(
                "in (rearranging {:.0}% of late reads' time)",
                detile as f64 / 10.0
            )
        } else {
            "out (decoding and rearranging under the line)".to_owned()
        },
        if g.valid {
            ""
        } else {
            " (too short to judge: under 10 minutes in the world or under 8 hitches)"
        }
    );
    v.confidence = if g.hitches == 0 {
        0.0
    } else {
        g.recorded as f32 / g.hitches as f32
    };
    v.next.push(
        if !g.valid {
            "run 10 minutes or more in the world with 8 hitches or more to judge Gate 0"
        } else if go {
            "build the learning library (A1, A3, A4)"
        } else {
            "the library shrinks: streaming is not what the hitches wait for"
        }
        .into(),
    );
    if g.a2 {
        v.next.push(
            "keep A2 (the PC-layout copy); check the share of buffers rearranged whole on the CPU"
                .into(),
        );
    }
    if let (Some(first), Some(last)) = (view.frames.first(), view.frames.last()) {
        v.frames = (first.frame(), last.frame());
        v.us = (first.time_us(), last.time_us());
    }
    // Review of waves 0-2: with the polls not followed the strong link is no measurement.
    if view.events_of(EventKind::StreamAtHitch).any(|e| StreamAtHitch::of(e).polls_untracked) {
        v.missing.push(
            "the title's polls were not followed (CMAC_DSTORAGE_BARRIER_PRIO=0): the polled waits and strong links read 0 unmeasured"
                .into(),
        );
    }
    v.key = "stream_at_hitch".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;

    /// `n` frames of 16 ms; the `hitches` given are 100 ms. Each hitch and every 60th other frame
    /// get an 897 after their record (`weak` hitch indexes late, `weak_controls` controls late,
    /// `strong` hitches polled 40 ms).
    fn run(
        n: usize,
        hitches: &[usize],
        weak: &[usize],
        strong: &[usize],
        weak_controls: usize,
    ) -> (Vec<FrameRec>, Vec<EventRec>) {
        let mut frames = Vec::new();
        let mut events = Vec::new();
        let mut t = 0;
        let mut controls = 0;
        for i in 0..n {
            let us = if hitches.contains(&i) {
                100_000
            } else {
                16_000
            };
            t += us;
            let mut f = FrameRec::ZERO;
            f.set(Col::Frame, i as u64);
            f.set(Col::TimeUs, t);
            f.set(Col::FrameUs, us);
            frames.push(f);
            let s = if hitches.contains(&i) {
                Some(StreamAtHitch {
                    amd: true,
                    late_finished: u64::from(weak.contains(&i)),
                    polled_wait_4ms: if strong.contains(&i) { 10 } else { 0 },
                    ..Default::default()
                })
            } else if i % 60 == 59 {
                controls += 1;
                Some(StreamAtHitch {
                    amd: true,
                    control: true,
                    late_finished: u64::from(controls <= weak_controls),
                    ..Default::default()
                })
            } else {
                None
            };
            if let Some(s) = s {
                let (aux, p) = s.event();
                events.push(EventRec {
                    id: events.len() as u64 + 1,
                    us: t + 10,
                    frame: i as u32,
                    kind: EventKind::StreamAtHitch as u16,
                    aux,
                    p,
                    ..Default::default()
                });
            }
        }
        (frames, events)
    }

    fn view<'a>(f: &'a [FrameRec], e: &'a [EventRec]) -> View<'a> {
        View {
            frames: f,
            events: e,
            history: &[],
            source: Source::None,
            online: false,
        }
    }

    fn hitches(n: usize) -> Vec<usize> {
        (0..n).map(|k| 200 + k * 180).collect()
    }

    #[test]
    fn an_event_recorded_after_its_frame_is_found_by_its_number() {
        let h = hitches(3);
        let (f, e) = run(1_000, &h, &h, &[], 0);
        let found = of_frame(&f, h[0], &e).expect("the hitch's 897");
        assert_eq!(u64::from(found.frame), f[h[0]].frame());
        assert!(found.us > f[h[0]].time_us(), "recorded after the record");
        assert!(
            of_frame(&f, h[0] - 1, &e).is_none(),
            "the frame before has none"
        );
        assert!(of_frame(&f, 3, &e).is_none());
    }

    #[test]
    fn the_links_follow_gate_0s_definitions() {
        let late = StreamAtHitch {
            late_finished: 1,
            ..Default::default()
        };
        assert_eq!(
            link(&late, 50_000),
            Link {
                weak: true,
                strong: false
            }
        );
        let old = StreamAtHitch {
            oldest_waiting_us: 50_000,
            ..Default::default()
        };
        assert!(link(&old, 0).weak);
        let young = StreamAtHitch {
            oldest_waiting_us: 49_999,
            ..Default::default()
        };
        assert!(!link(&young, 0).weak);
        // Strong: 16 ms at least, and a third of the excess.
        let polled = StreamAtHitch {
            polled_wait_4ms: 4,
            ..Default::default()
        };
        assert!(link(&polled, 30_000).strong);
        assert!(
            !link(&polled, 60_000).strong,
            "16 ms is under a third of 60 ms"
        );
        assert!(
            !link(
                &StreamAtHitch {
                    polled_wait_4ms: 3,
                    ..Default::default()
                },
                0
            )
            .strong
        );
    }

    #[test]
    fn twenty_hitches_eight_late_against_three_of_sixty_controls_is_a_go() {
        let h = hitches(20);
        // 38,000 frames of 16 ms: over 10 minutes, so the run is long enough to judge.
        let (f, e) = run(38_000, &h, &h[..8], &[], 3);
        let g = gate0_a(&view(&f, &e));
        assert_eq!((g.hitches, g.recorded, g.weak, g.strong), (20, 20, 8, 0));
        assert!(g.control_n >= 60, "{}", g.control_n);
        assert!(g.lift() >= 2.0);
        assert!(g.go && g.valid);
        let v = stream_at_hitch(&view(&f, &e));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("8 of 20"), "{}", v[0].title);
        assert!(v[0].cause.contains("go"), "{}", v[0].cause);
    }

    #[test]
    fn the_same_with_half_the_controls_late_is_no_go() {
        let h = hitches(20);
        let (f, e) = run(3_700, &h, &h[..8], &[], 40);
        let g = gate0_a(&view(&f, &e));
        assert!(g.lift() < 2.0, "{}", g.lift());
        assert!(!g.go);
        assert_eq!(stream_at_hitch(&view(&f, &e))[0].severity, Severity::Info);
    }

    /// Review of waves 0-2: a run whose polls were not followed says its strong links are
    /// unmeasured, not 0.
    #[test]
    fn polls_not_followed_are_named_missing() {
        let h = hitches(20);
        let (f, mut e) = run(3_700, &h, &h[..8], &[], 3);
        let said = |e: &[EventRec]| stream_at_hitch(&view(&f, e))[0].missing.iter().any(|m| m.contains("not followed"));
        assert!(!said(&e));
        for ev in &mut e {
            ev.aux |= 1 << 6;
        }
        assert!(StreamAtHitch::of(&e[0]).polls_untracked);
        assert!(said(&e));
    }

    #[test]
    fn strong_links_alone_carry_the_gate() {
        let h = hitches(20);
        let (f, e) = run(3_700, &h, &[], &h[..2], 0);
        let g = gate0_a(&view(&f, &e));
        assert_eq!((g.weak, g.strong), (0, 2));
        assert!(g.go, "10% strong");
    }

    #[test]
    fn a_linked_01_low_is_a_go() {
        // Two hitches in 3,000 frames: the 99.9th percentile line is a hitch; both polled.
        let h = vec![500, 2_000];
        let (f, e) = run(3_000, &h, &[], &h, 0);
        let g = gate0_a(&view(&f, &e));
        assert!(g.low01_frames >= 2);
        assert_eq!(g.low01_linked, g.low01_frames.min(2));
        assert!(g.go);
    }

    #[test]
    fn the_903_split_is_weighted_by_late_reads_and_decides_a2() {
        let mut e = Vec::new();
        for (late, detile) in [(10, 200), (30, 100)] {
            let (aux, p) = StreamCostMinute {
                late,
                queue_permille: 500,
                read_permille: 100,
                decode_permille: 200,
                detile_permille: detile,
                ..Default::default()
            }
            .event();
            e.push(EventRec {
                kind: EventKind::StreamCostMinute as u16,
                aux,
                p,
                ..Default::default()
            });
        }
        let f = run(10, &[], &[], &[], 0).0;
        let g = gate0_a(&view(&f, &e));
        assert_eq!(g.late_reads, 40);
        assert_eq!(g.late_split_permille, [500, 100, 200, 125]);
        assert!(g.a2);
    }

    #[test]
    fn no_events_in_a_cmac_run_says_what_is_missing_and_nothing_elsewhere() {
        let h = hitches(3);
        let (f, _) = run(1_000, &h, &[], &[], 0);
        assert!(
            stream_at_hitch(&view(&f, &[])).is_empty(),
            "no engine meta: nothing"
        );
        let online = View {
            online: true,
            ..view(&f, &[])
        };
        assert!(stream_at_hitch(&online).is_empty());
    }

    fn shape(aux: u16) -> EventRec {
        EventRec {
            id: 1,
            kind: EventKind::SubmitShape as u16,
            aux,
            ..Default::default()
        }
    }

    #[test]
    fn a_cmac_run_says_897_is_missing_only_on_an_amd_card() {
        // Review waves 0-2 (stream_hitch.rs:195): other cards' reports stay as they were.
        let h = hitches(3);
        let (f, _) = run(1_000, &h, &[], &[], 0);
        let mut s = crate::read::Session::default();
        s.meta.push(crate::read::MetaEntry {
            us: 0,
            key: "engine".into(),
            value: "cmac".into(),
        });
        let with = |e: &[EventRec]| {
            stream_at_hitch(&View {
                source: Source::Session(&s),
                ..view(&f, e)
            })
        };
        assert!(with(&[]).is_empty(), "no 860: the card is not known");
        assert!(with(&[shape(0)]).is_empty(), "another vendor's card");
        let v = with(&[shape(crate::detect::submit_shape::AUX_AMD)]);
        assert_eq!(v.len(), 1);
        assert!(v[0].title.contains("not measured"), "{}", v[0].title);
    }

    #[test]
    fn a_short_run_that_would_go_is_no_warning() {
        // Review waves 0-2 (stream_hitch.rs:174): under 10 minutes it only measures.
        let h = hitches(20);
        let (f, e) = run(3_700, &h, &h[..8], &[], 3);
        let g = gate0_a(&view(&f, &e));
        assert!(g.go && !g.valid);
        let v = stream_at_hitch(&view(&f, &e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].next[0].contains("10 minutes"), "{:?}", v[0].next);
        // Under 1,000 frames the 0.1% low is one frame: one linked hitch alone, no warning.
        let one = vec![500];
        let (f, e) = run(900, &one, &[], &one, 0);
        let g = gate0_a(&view(&f, &e));
        assert!(g.go && !g.valid);
        assert_eq!(stream_at_hitch(&view(&f, &e))[0].severity, Severity::Info);
    }
}
