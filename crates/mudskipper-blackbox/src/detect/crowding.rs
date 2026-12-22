//! Lane rw-cores (2026-12-20): whether our threads crowd the title's job
//! workers off the fast cores (events `cpu_kind` 318, `cpu_cores` 319,
//! `core_moves` 320).
//!
//! Why: in the user's city drives of 2026-12-20 (recordings 171719 and
//! 180017) 126 of 201 hitches were the title late: its job workers (started
//! at title+0x2215ea0, at "highest", held to the console's processors 0-7,
//! the first four fast cores) ran 302 ms of processor time in a late frame
//! against 140 ms in a smooth one, while our helpers and the translators of
//! submitted lists were held to all sixteen fast processors, those four
//! cores among them, and the translators ran about 210 ms a frame.
//!
//! - `cpu_crowding` (210): of the hitches the title was late for, how many
//!   fell in a second when ours ran two or more processors' worth on the fast
//!   cores while the fast cores were 80 % busy or more; by the switches'
//!   side (`core_moves`' bits) for an in-launch A/B.
//! - `cpu_kinds` (211): processor time a frame by kind of thread of ours and
//!   the title's, and where it ran.

use super::{Severity, Verdict, View, hitch};
use crate::payload::unpack_u32x2;
use crate::schema::{EventKind, EventRec, StrId};

/// Ours on the fast cores in a second (µs) from which the second is crowded:
/// two processors' worth.
pub const OURS_FAST_US: u64 = 2_000_000;
/// The fast cores' busy share (per mille) from which a second is crowded.
pub const FAST_BUSY: u64 = 800;
/// The share of title-late hitches in crowded seconds from which it warns.
pub const WARN_SHARE: f64 = 0.5;
/// Title-late hitches needed for a warning.
pub const WARN_HITCHES: usize = 5;

/// One second's reading (`cpu_cores` with its `core_moves`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Second {
    /// The event's time (the end of its window).
    us: u64,
    frames: u64,
    ours: u64,
    ours_fast: u64,
    workers: u64,
    title_other: u64,
    fast_busy: u64,
    slow_busy: u64,
    /// `core_moves`' switch bits (0 where none came with it).
    bits: u16,
}

impl Second {
    fn crowded(&self) -> bool {
        self.ours_fast >= OURS_FAST_US && self.fast_busy >= FAST_BUSY
    }
}

/// The seconds, in time order, each with the switch bits of the
/// `core_moves` recorded with it (the same frame, else none).
fn seconds(cores: &[&EventRec], moves: &[&EventRec]) -> Vec<Second> {
    let mut v: Vec<Second> = cores
        .iter()
        .map(|e| {
            let [ours, ours_fast] = unpack_u32x2(e.p[0]);
            let [workers, _] = unpack_u32x2(e.p[1]);
            let [title_other, _] = unpack_u32x2(e.p[2]);
            let [fast_busy, slow_busy] = unpack_u32x2(e.p[3]);
            let bits = moves.iter().find(|m| m.frame == e.frame).map_or(0, |m| m.aux & 0x7fff);
            Second {
                us: e.us,
                frames: u64::from(e.aux & 0x7fff),
                ours,
                ours_fast,
                workers,
                title_other,
                fast_busy,
                slow_busy,
                bits,
            }
        })
        .collect();
    v.sort_by_key(|s| s.us);
    v
}

/// The second whose window holds the time `us` (the first that ended at or
/// after it).
fn second_at(seconds: &[Second], us: u64) -> Option<&Second> {
    seconds.get(seconds.partition_point(|s| s.us < us))
}

/// Ms a frame of `pick` over `seconds`.
fn per_frame(seconds: &[&Second], pick: impl Fn(&Second) -> u64) -> f64 {
    let frames: u64 = seconds.iter().map(|s| s.frames).sum();
    if frames == 0 { 0.0 } else { seconds.iter().map(|s| pick(s)).sum::<u64>() as f64 / frames as f64 / 1000.0 }
}

/// The title-late hitches in crowded seconds against all title-late ones,
/// by the switches' side, and ours and the workers' time in late seconds
/// against the others.
pub fn cpu_crowding(view: &View<'_>) -> Vec<Verdict> {
    let cores: Vec<&EventRec> = view.events_of(EventKind::CpuCores).collect();
    if cores.is_empty() {
        return Vec::new();
    }
    let moves: Vec<&EventRec> = view.events_of(EventKind::CoreMoves).collect();
    let secs = seconds(&cores, &moves);
    let late: Vec<hitch::Hitch> = hitch::attribute(view).into_iter().filter(|h| h.cause == hitch::Cause::Title).collect();
    let mut crowded = 0usize;
    // (By `MUD_CORES_SPARE_WORKERS`' side: late, crowded.)
    let mut by_side = [(0usize, 0usize); 2];
    let mut late_secs: Vec<&Second> = Vec::new();
    for h in &late {
        let Some(s) = second_at(&secs, view.frames[h.index].time_us()) else { continue };
        let side = usize::from(s.bits & 1 != 0);
        by_side[side].0 += 1;
        if s.crowded() {
            crowded += 1;
            by_side[side].1 += 1;
        }
        if !late_secs.iter().any(|x| x.us == s.us) {
            late_secs.push(s);
        }
    }
    let others: Vec<&Second> = secs.iter().filter(|s| !late_secs.iter().any(|x| x.us == s.us)).collect();
    let n = late.len();
    let share = if n == 0 { 0.0 } else { crowded as f64 / n as f64 };
    let severity = if n >= WARN_HITCHES && share >= WARN_SHARE { Severity::Warning } else { Severity::Info };
    let crowded_secs = secs.iter().filter(|s| s.crowded()).count();
    let mut v = Verdict::new(
        severity,
        format!(
            "{crowded} of {n} hitches of the title being late came while ours crowded the fast cores ({:.0} %); {crowded_secs} of {} \
             seconds crowded",
            share * 100.0,
            secs.len()
        ),
    );
    let both = |pick: &dyn Fn(&Second) -> u64| (per_frame(&late_secs, pick), per_frame(&others, pick));
    let (ours_l, ours_o) = both(&|s| s.ours);
    let (fast_l, fast_o) = both(&|s| s.ours_fast);
    let (work_l, work_o) = both(&|s| s.workers);
    let (other_l, other_o) = both(&|s| s.title_other);
    let busy = |ss: &[&Second], pick: fn(&Second) -> u64| {
        if ss.is_empty() { 0.0 } else { ss.iter().map(|s| pick(s)).sum::<u64>() as f64 / ss.len() as f64 / 10.0 }
    };
    v.what = format!(
        "a frame, in seconds with a title-late hitch against the others: ours {ours_l:.1} against {ours_o:.1} ms ({fast_l:.1} against \
         {fast_o:.1} on the fast cores), the title's job workers {work_l:.1} against {work_o:.1} ms, its other threads {other_l:.1} \
         against {other_o:.1} ms; the fast cores busy {:.0} against {:.0} %, the slow {:.0} against {:.0} %. By \
         MUD_CORES_SPARE_WORKERS: off {} late, {} crowded; on {} late, {} crowded.",
        busy(&late_secs, |s| s.fast_busy),
        busy(&others, |s| s.fast_busy),
        busy(&late_secs, |s| s.slow_busy),
        busy(&others, |s| s.slow_busy),
        by_side[0].0,
        by_side[0].1,
        by_side[1].0,
        by_side[1].1,
    );
    v.cause = if severity == Severity::Warning {
        "our threads take the fast cores the title's job workers are held to (the console's 0-7: four fast cores), so its workers \
         run late while it streams"
            .into()
    } else {
        "the title's late frames are not mostly seconds of ours on the fast cores: its own work grew (streaming), or the slow cores"
            .into()
    };
    v.confidence = if n == 0 { 0.2 } else { 0.5 };
    if let (Some(a), Some(b)) = (cores.first(), cores.last()) {
        v.frames = (u64::from(a.frame), u64::from(b.frame));
        v.us = (a.us, b.us);
    }
    v.next.push(
        "a city drive with MUD_CORE_RULES=all; MUD_THIN_FAST_MAX=4; MUD_CORES_AHEAD_SLOW=1; MUD_AB=60,MUD_CORES_SPARE_WORKERS: \
         compare the title-late hitches a minute by phase"
            .into(),
    );
    v.key = "cpu:crowding".into();
    vec![v]
}

/// Processor time a frame by kind of ours (critical or ahead, where held),
/// and the title's; the translators' moves.
pub fn cpu_kinds(view: &View<'_>) -> Vec<Verdict> {
    let kinds: Vec<&EventRec> = view.events_of(EventKind::CpuKind).collect();
    let cores: Vec<&EventRec> = view.events_of(EventKind::CpuCores).collect();
    if kinds.is_empty() && cores.is_empty() {
        return Vec::new();
    }
    let moves: Vec<&EventRec> = view.events_of(EventKind::CoreMoves).collect();
    let secs = seconds(&cores, &moves);
    let frames: u64 = secs.iter().map(|s| s.frames).sum::<u64>().max(1);
    // (Name, critical, held, µs, fast µs, slow µs, threads at most.)
    let mut rows: Vec<(String, bool, u16, u64, u64, u64, u64)> = Vec::new();
    for e in &kinds {
        let name = view.string(StrId(e.text)).unwrap_or("?").to_string();
        let [threads, _] = unpack_u32x2(e.p[3]);
        let held = (e.aux >> 1) & 3;
        match rows.iter_mut().find(|r| r.0 == name) {
            Some(r) => {
                r.3 += e.p[0];
                r.4 += e.p[1];
                r.5 += e.p[2];
                r.6 = r.6.max(threads);
                r.2 |= held;
            }
            None => rows.push((name, e.aux & 1 != 0, held, e.p[0], e.p[1], e.p[2], threads)),
        }
    }
    rows.sort_by_key(|a| std::cmp::Reverse(a.3));
    let ms = |us: u64| us as f64 / frames as f64 / 1000.0;
    let held = |h: u16| ["anywhere", "fast cores", "slow cores", "both"][usize::from(h & 3)];
    let all: Vec<&Second> = secs.iter().collect();
    let (ours, ours_fast) = (per_frame(&all, |s| s.ours), per_frame(&all, |s| s.ours_fast));
    let mut v = Verdict::new(
        Severity::Info,
        format!(
            "our threads {ours:.1} ms of processor a frame ({ours_fast:.1} on the fast cores), the title's job workers {:.1}, its \
             other threads {:.1}",
            per_frame(&all, |s| s.workers),
            per_frame(&all, |s| s.title_other)
        ),
    );
    let mut what: Vec<String> = rows
        .iter()
        .map(|r| {
            format!(
                "{} {:.1} ms ({}, held: {}, fast {:.1}, slow {:.1}, {} threads)",
                r.0,
                ms(r.3),
                if r.1 { "critical" } else { "ahead" },
                held(r.2),
                ms(r.4),
                ms(r.5),
                r.6
            )
        })
        .collect();
    let sum = |k: usize, high: bool| -> u64 { moves.iter().map(|e| unpack_u32x2(e.p[k])[usize::from(high)]).sum() };
    let n_moves = moves.len().max(1) as u64;
    what.push(format!(
        "the translators' moves {} processor-set and {} priority calls a second; submitted stretches on the fast cores {}, kept off \
         by MUD_THIN_FAST_MAX {}",
        sum(0, false) / n_moves,
        sum(0, true) / n_moves,
        sum(1, false),
        sum(1, true)
    ));
    v.what = what.join("; ");
    v.cause = "where our processor time goes, by kind; the critical kinds are what the submitting line waits for now".into();
    v.confidence = 0.7;
    if let (Some(a), Some(b)) = (kinds.first().or(cores.first()), kinds.last().or(cores.last())) {
        v.frames = (u64::from(a.frame), u64::from(b.frame));
        v.us = (a.us, b.us);
    }
    v.key = "cpu:kinds".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;
    use crate::payload::pack_u32x2;
    use crate::schema::{Col, FrameRec};

    fn frame(n: u64, ms: u64, at_us: u64) -> FrameRec {
        let mut f = FrameRec::ZERO;
        f.set(Col::Frame, n);
        f.set(Col::FrameUs, ms * 1000);
        f.set(Col::TimeUs, at_us);
        f
    }

    fn cores(frame: u32, us: u64, ours_fast: u64, busy: u64) -> EventRec {
        EventRec {
            id: u64::from(frame),
            us,
            frame,
            kind: EventKind::CpuCores as u16,
            aux: 50,
            p: [pack_u32x2(ours_fast + 1_000_000, ours_fast), pack_u32x2(7_000_000, 7_000_000), pack_u32x2(2_000_000, 8), pack_u32x2(busy, 300)],
            ..Default::default()
        }
    }

    /// Frames of 20 ms; hitches of 90 ms with the title's threads off the
    /// processor at the given frames.
    fn frames(late: &[u64]) -> Vec<FrameRec> {
        let mut t = 0;
        (1..=200)
            .map(|n| {
                let ms = if late.contains(&n) { 90 } else { 20 };
                t += ms * 1000;
                let mut f = frame(n, ms, t);
                if late.contains(&n) {
                    f.set(Col::TitleOffCpuUs, 60_000);
                }
                f
            })
            .collect()
    }

    #[test]
    fn late_hitches_in_crowded_seconds_warn() {
        let late = [60, 80, 100, 120, 140, 160];
        let fs = frames(&late);
        // One second each 50 frames; all crowded.
        let e: Vec<EventRec> =
            (1..=4u32).map(|k| cores(k * 50, fs[(k * 50 - 1) as usize].time_us(), 3_000_000, 900)).collect();
        let v = cpu_crowding(&View { frames: &fs, events: &e, history: &[], source: Source::None, online: false });
        assert_eq!(v.len(), 1);
        assert!(v[0].title.starts_with("6 of 6 hitches"), "{}", v[0].title);
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].what.contains("off 6 late, 6 crowded"), "{}", v[0].what);
    }

    #[test]
    fn quiet_fast_cores_are_not_crowded() {
        let late = [60, 80, 100, 120, 140, 160];
        let fs = frames(&late);
        let e: Vec<EventRec> =
            (1..=4u32).map(|k| cores(k * 50, fs[(k * 50 - 1) as usize].time_us(), 500_000, 900)).collect();
        let v = cpu_crowding(&View { frames: &fs, events: &e, history: &[], source: Source::None, online: false });
        assert!(v[0].title.starts_with("0 of 6 hitches"), "{}", v[0].title);
        assert_eq!(v[0].severity, Severity::Info);
        let none = cpu_crowding(&View { frames: &fs, events: &[], history: &[], source: Source::None, online: false });
        assert!(none.is_empty());
    }

    #[test]
    fn a_second_is_the_window_ending_at_or_after() {
        let s = [Second { us: 10, ..Second::default() }, Second { us: 20, ..Second::default() }];
        assert_eq!(second_at(&s, 5).map(|s| s.us), Some(10));
        assert_eq!(second_at(&s, 10).map(|s| s.us), Some(10));
        assert_eq!(second_at(&s, 11).map(|s| s.us), Some(20));
        assert_eq!(second_at(&s, 21), None);
    }
}
