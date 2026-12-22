//! Lane jitter (swarm 6 D03, 2026-12-22): the jitter the title feeds the
//! upscaler, from the HLE's `fidelityfx/jitter.rs` (with
//! `MUD_FSR_JITTER_COUNTERS`).
//!
//! - `upscaler_jitter_stuck` (554), from event `upscaler_jitter` (670): per
//!   window, the share of 0,0 and the distinct phases; a stuck stretch is a
//!   problem (no temporal super-resolution detail).
//! - `upscaler_jitter_path` (555), from events 671 and 670: refused offset
//!   queries (the title then reads uninitialised stack values), a jitter fed
//!   that is not one asked for, out-of-range values; who answered.
//! - `upscaler_jitter_sequence` (556), from event 672: each sampled burst
//!   against FSR's Halton sequence.

use super::{Severity, Verdict, View};
use crate::payload::unpack_u16x4;
use crate::schema::{EventKind, EventRec};

/// Dispatches a window needs to be judged (loading screens drop out).
pub const MIN_WINDOW: u64 = 30;

fn cite(v: &mut Verdict, events: &[&EventRec]) {
    if let (Some(first), Some(last)) = (events.first(), events.last()) {
        v.frames = (u64::from(first.frame), u64::from(last.frame));
        v.us = (first.us, last.us);
    }
    v.events = events.iter().take(8).map(|e| e.id).collect();
}

/// A packed jitter value (1/50000 px from 32768) in pixels.
pub fn unq(u: u64) -> f64 {
    (u as f64 - 32768.0) / 50000.0
}

/// The SDK's Halton value (a local copy of the HLE's: this crate does not
/// depend on it).
pub fn halton(index: i64, base: i64) -> f64 {
    let (mut f, mut r, mut i) = (1.0f64, 0.0f64, index);
    while i > 0 {
        f /= base as f64;
        r += f * (i % base) as f64;
        i /= base;
    }
    r
}

/// FSR's offset for `index` (already within the phase count).
fn offset(index: i64) -> [f64; 2] {
    [halton(index + 1, 2) - 0.5, halton(index + 1, 3) - 0.5]
}

fn median(mut v: Vec<u64>) -> u64 {
    if v.is_empty() {
        return 0;
    }
    v.sort_unstable();
    v[v.len() / 2]
}

fn fix_name(aux: u16) -> &'static str {
    match aux {
        1 => "auto",
        2 => "clean",
        3 => "own",
        _ => "off",
    }
}

/// `upscaler_jitter_stuck` (554).
pub fn upscaler_jitter_stuck(view: &View<'_>) -> Vec<Verdict> {
    let all: Vec<&EventRec> = view.events_of(EventKind::UpscalerJitter).collect();
    let judged: Vec<&EventRec> = all.iter().copied().filter(|e| unpack_u16x4(e.p[0])[0] >= MIN_WINDOW).collect();
    if judged.is_empty() {
        return Vec::new();
    }
    let stuck = |e: &EventRec| {
        let [d, zero, _, distinct] = unpack_u16x4(e.p[0]);
        zero * 2 >= d || distinct <= 2
    };
    let (mut run, mut longest, mut stuck_n) = (0usize, 0usize, 0usize);
    let mut first_stuck: Option<&EventRec> = None;
    for e in &judged {
        if stuck(e) {
            run += 1;
            stuck_n += 1;
            first_stuck.get_or_insert(e);
            longest = longest.max(run);
        } else {
            run = 0;
        }
    }
    let dispatched: u64 = judged.iter().map(|e| unpack_u16x4(e.p[0])[0]).sum();
    let zero: u64 = judged.iter().map(|e| unpack_u16x4(e.p[0])[1]).sum();
    let med = median(judged.iter().map(|e| unpack_u16x4(e.p[0])[3]).collect());
    let phases = unpack_u16x4(judged.last().map_or(0, |e| e.p[2]))[3];
    let few = phases > 0 && med * 2 < phases;
    let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    for e in &judged {
        if e.p[1] != 0 {
            let [a, b, c, d] = unpack_u16x4(e.p[1]);
            lo = [lo[0].min(unq(a)), lo[1].min(unq(c))];
            hi = [hi[0].max(unq(b)), hi[1].max(unq(d))];
        }
    }
    let range = if lo[0] <= hi[0] {
        format!("x [{:.4}, {:.4}] y [{:.4}, {:.4}]", lo[0], hi[0], lo[1], hi[1])
    } else {
        "no finite value".into()
    };
    let zero_pct = zero * 100 / dispatched.max(1);
    let severity = if longest >= 3 {
        Severity::Problem
    } else if stuck_n > 0 || few {
        Severity::Warning
    } else {
        Severity::Info
    };
    let title = if severity == Severity::Info {
        format!("jitter healthy: median {med} distinct of expected {phases}, zero share {zero_pct}%, range {range}")
    } else {
        format!(
            "jitter stuck in {stuck_n} of {} window(s) ({longest} in a row): median {med} distinct of expected {phases}, zero share {zero_pct}%, range {range}",
            judged.len()
        )
    };
    let mut v = Verdict::new(severity, title);
    v.what = format!(
        "Windows of about a second with {MIN_WINDOW} or more upscalings ({} of {}): a window is stuck when half or more \
         of its jitters are 0,0 or the last 64 hold 2 distinct values or fewer (frozen, zero or not).",
        judged.len(),
        all.len()
    );
    v.cause = match severity {
        Severity::Info => "the title feeds FSR changing sub-pixel offsets: its temporal super-resolution gets them".into(),
        _ if stuck_n == 0 => "fewer distinct phases than FSR's phase count: part of the temporal detail is lost".into(),
        _ => "the jitter stays 0,0 or frozen: FSR gets no sub-pixel offsets, so fine detail is soft and thin lines alias \
              (a refused offset query leaves the title reading stack values)"
            .into(),
    };
    if severity != Severity::Info {
        v.next.push("set MUD_FSR_JITTER_FIX=auto (or clean, then own) and read 555".into());
    }
    v.confidence = 0.8;
    let cited: Vec<&EventRec> = match first_stuck {
        Some(f) => judged.iter().copied().filter(|e| e.id >= f.id).collect(),
        None => judged.clone(),
    };
    cite(&mut v, &cited);
    v.key = "upscaler:jitter_stuck".into();
    vec![v]
}

/// `upscaler_jitter_path` (555).
pub fn upscaler_jitter_path(view: &View<'_>) -> Vec<Verdict> {
    let windows: Vec<&EventRec> = view.events_of(EventKind::UpscalerJitter).collect();
    let queries: Vec<&EventRec> = view.events_of(EventKind::UpscalerJitterQuery).collect();
    if windows.is_empty() && queries.is_empty() {
        return Vec::new();
    }
    let sum = |i: usize| queries.iter().map(|e| unpack_u16x4(e.p[0])[i]).sum::<u64>();
    let (asked, refused, answered, count_queries) = (sum(0), sum(1), sum(2), sum(3));
    let refused_unfixed: u64 = queries.iter().filter(|e| e.aux == 0).map(|e| unpack_u16x4(e.p[0])[1]).sum();
    let mode = queries.last().map_or(0, |e| e.aux);
    // Windows with offset queries: the jitter fed should be one asked for.
    let queried: Vec<&&EventRec> = windows.iter().filter(|e| e.aux & 1 == 0).collect();
    let dispatched: u64 = queried.iter().map(|e| unpack_u16x4(e.p[0])[0]).sum();
    let fed: u64 = queried.iter().map(|e| unpack_u16x4(e.p[2])[0]).sum();
    let out_of_range: u64 = windows.iter().map(|e| unpack_u16x4(e.p[2])[1]).sum();
    let own_sequence = !windows.is_empty() && queried.is_empty() && asked == 0;
    let not_fed = asked > 0 && dispatched > 0 && fed * 10 < dispatched * 9;
    let mut problems = Vec::new();
    if refused_unfixed > 0 {
        problems.push(format!("the title read uninitialised jitter {refused_unfixed} times (offset query refused, the fix off)"));
    }
    if not_fed {
        problems.push(format!(
            "the jitter asked for is not the one fed: {fed} of {dispatched} upscalings fed as queried (slot order or a second writer)"
        ));
    }
    if out_of_range > 0 {
        problems.push(format!("{out_of_range} jitter value(s) non-finite or past 0.5 px"));
    }
    let who = if own_sequence {
        "title uses its own sequence (no 0x10005 queries)".to_owned()
    } else if answered > 0 {
        format!("offset answered by us ({}) {answered} of {asked} times, {refused} refused by the runtime", fix_name(mode))
    } else {
        format!("offset answered by the runtime ({asked} queries, {refused} refused; fix {})", fix_name(mode))
    };
    let severity = if problems.is_empty() { Severity::Info } else { Severity::Warning };
    let title = if problems.is_empty() {
        format!("Jitter path: {who}; {count_queries} phase-count query(ies)")
    } else {
        format!("Jitter path: {}; {who}", problems.join("; "))
    };
    let mut v = Verdict::new(severity, title);
    v.what = format!(
        "The title asks FidelityFX for each frame's offset (query 0x10005) and ignores the code: a refusal leaves it reading \
         its stack. {asked} offset queries, {refused} refused, {answered} answered by us (MUD_FSR_JITTER_FIX={}); \
         {fed} of {dispatched} upscalings in queried windows fed one of the last two answers.",
        fix_name(mode)
    );
    v.cause = if refused_unfixed > 0 {
        "the PC runtime refuses the title's offset query (its chain, likely): the jitter is whatever was on the stack".into()
    } else if not_fed {
        "the dispatch's jitter is not the queried one: another writer, or a slot order not as expected".into()
    } else if out_of_range > 0 {
        "a jitter past half a pixel or not a number reaches FSR".into()
    } else {
        "the jitter path is as the SDK's".into()
    };
    if refused_unfixed > 0 {
        v.next.push("set MUD_FSR_JITTER_FIX=auto and check 554 and 556".into());
    }
    v.confidence = 0.8;
    let mut cited: Vec<&EventRec> = queries.iter().chain(windows.iter()).copied().collect();
    cited.sort_by_key(|e| e.id);
    cite(&mut v, &cited);
    v.key = "upscaler:jitter_path".into();
    vec![v]
}

/// One burst's judgement.
struct Burst {
    no: u16,
    samples: Vec<[u64; 4]>,
    matched: usize,
    sign: f64,
    longest_same: usize,
    period: Option<usize>,
}

fn judge(no: u16, samples: Vec<[u64; 4]>) -> Burst {
    let near = |s: &[u64; 4], o: [f64; 2], sign: f64| {
        (unq(s[0]) - sign * o[0]).abs() <= 2e-5 && (unq(s[1]) - sign * o[1]).abs() <= 2e-5
    };
    let fits = |s: &[u64; 4], sign: f64| {
        if s[2] != 0xffff {
            near(s, offset(s[2] as i64), sign)
        } else {
            (0..128).any(|i| near(s, offset(i), sign))
        }
    };
    let plus = samples.iter().filter(|s| fits(s, 1.0)).count();
    let minus = samples.iter().filter(|s| fits(s, -1.0)).count();
    let (matched, sign) = if minus > plus { (minus, -1.0) } else { (plus, 1.0) };
    let (mut run, mut longest_same) = (0usize, 0usize);
    for (i, s) in samples.iter().enumerate() {
        run = if i > 0 && samples[i - 1][..2] == s[..2] { run + 1 } else { 1 };
        longest_same = longest_same.max(run);
    }
    let n = samples.len();
    let period = (1..n).find(|&p| (0..n - p).all(|i| samples[i][..2] == samples[i + p][..2]));
    Burst { no, samples, matched, sign, longest_same, period }
}

/// `upscaler_jitter_sequence` (556).
pub fn upscaler_jitter_sequence(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::UpscalerJitterSample).collect();
    if events.is_empty() {
        return Vec::new();
    }
    let mut bursts: Vec<Burst> = Vec::new();
    let mut cur: Option<(u16, Vec<[u64; 4]>)> = None;
    for e in &events {
        let s = e.p.map(unpack_u16x4);
        match &mut cur {
            Some((no, v)) if *no == e.aux => v.extend(s),
            _ => {
                if let Some((no, v)) = cur.take() {
                    bursts.push(judge(no, v));
                }
                cur = Some((e.aux, s.to_vec()));
            }
        }
    }
    if let Some((no, v)) = cur {
        bursts.push(judge(no, v));
    }
    let bad = |b: &Burst| b.matched * 10 < b.samples.len() * 9 || b.longest_same >= 4;
    let worst = bursts.iter().find(|b| bad(b));
    let b = worst.unwrap_or_else(|| bursts.last().expect("a burst"));
    let first: Vec<String> =
        b.samples.iter().take(8).map(|s| format!("({:.4}, {:.4})", unq(s[0]), unq(s[1]))).collect();
    let period = b.period.map_or("no repeat in the burst".to_owned(), |p| format!("period {p}"));
    let sign = if b.sign < 0.0 { "-" } else { "+" };
    let mut v = Verdict::new(
        if worst.is_some() { Severity::Warning } else { Severity::Info },
        format!(
            "burst {}: {} of {} match FSR's Halton (sign {sign}), {period}; the same value {} in a row at most; first: {}",
            b.no,
            b.matched,
            b.samples.len(),
            b.longest_same,
            first.join(" ")
        ),
    );
    v.what = format!(
        "{} burst(s) of consecutive jitters sampled; each value checked against FSR's Halton (bases 2 and 3, minus 0.5) for \
         its query's index, or any of the first 128 phases when no query came; {} burst(s) under 90% or with a value 4 or \
         more times in a row.",
        bursts.len(),
        bursts.iter().filter(|b| bad(b)).count()
    );
    v.cause = if worst.is_some() {
        "the jitter fed is not FSR's sequence (a runtime answer changed, the title's own sequence, or stuck values)".into()
    } else {
        "the jitter follows FSR's Halton sequence".into()
    };
    if worst.is_some() {
        v.next.push("read 555 (who answered the offset queries); MUD_FSR_JITTER_TRACE=1 for every dispatch".into());
    }
    v.confidence = 0.8;
    let cited: Vec<&EventRec> = events.iter().copied().filter(|e| e.aux == b.no).collect();
    cite(&mut v, &cited);
    v.key = "upscaler:jitter_sequence".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;
    use crate::payload::{pack_u16x4, pack_u32x2};

    fn ev(id: u64, kind: EventKind, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id, us: id * 1_000_000, frame: (id * 60) as u32, kind: kind as u16, aux, p, ..Default::default() }
    }

    fn view<'a>(e: &'a [EventRec]) -> View<'a> {
        View { frames: &[], events: e, history: &[], source: Source::None, online: false }
    }

    fn q(v: f64) -> u64 {
        ((v * 50000.0).round() as i64 + 32768).clamp(0, 65535) as u64
    }

    fn window(id: u64, d: u64, zero: u64, distinct: u64, aux: u16) -> EventRec {
        ev(
            id,
            EventKind::UpscalerJitter,
            aux,
            [pack_u16x4(d, zero, 0, distinct), pack_u16x4(q(-0.45), q(0.45), q(-0.45), q(0.45)), pack_u16x4(d, 0, 0, 23), pack_u32x2(0, 0)],
        )
    }

    #[test]
    fn nothing_without_events() {
        let e = [];
        assert!(upscaler_jitter_stuck(&view(&e)).is_empty());
        assert!(upscaler_jitter_path(&view(&e)).is_empty());
        assert!(upscaler_jitter_sequence(&view(&e)).is_empty());
    }

    #[test]
    fn healthy_windows_are_info() {
        let e: Vec<EventRec> = (1..=5).map(|i| window(i, 60, 0, 23, 0)).collect();
        let v = upscaler_jitter_stuck(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.starts_with("jitter healthy: median 23 distinct of expected 23, zero share 0%"), "{}", v[0].title);
        assert_eq!(v[0].key, "upscaler:jitter_stuck");
    }

    #[test]
    fn three_stuck_windows_are_a_problem() {
        let mut e: Vec<EventRec> = (1..=3).map(|i| window(i, 60, 60, 1, 0)).collect();
        e.push(window(4, 60, 0, 23, 0));
        assert_eq!(upscaler_jitter_stuck(&view(&e))[0].severity, Severity::Problem);
        let e = [window(1, 60, 60, 1, 0), window(2, 60, 0, 23, 0)];
        let v = upscaler_jitter_stuck(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].next[0].contains("MUD_FSR_JITTER_FIX=auto"));
        // Short windows (loading) are not judged.
        let e = [window(1, 10, 10, 1, 0), window(2, 10, 10, 1, 0), window(3, 10, 10, 1, 0), window(4, 60, 0, 23, 0)];
        assert_eq!(upscaler_jitter_stuck(&view(&e))[0].severity, Severity::Info);
    }

    #[test]
    fn frozen_constant_is_stuck() {
        let e = [window(1, 60, 0, 1, 0), window(2, 60, 0, 23, 0)];
        assert_eq!(upscaler_jitter_stuck(&view(&e))[0].severity, Severity::Warning);
    }

    #[test]
    fn too_few_phases_warn() {
        let e: Vec<EventRec> = (1..=5).map(|i| window(i, 60, 0, 8, 0)).collect();
        assert_eq!(upscaler_jitter_stuck(&view(&e))[0].severity, Severity::Warning);
    }

    fn query(id: u64, aux: u16, refused: u64, answered: u64) -> EventRec {
        ev(id, EventKind::UpscalerJitterQuery, aux, [pack_u16x4(60, refused, answered, 0), pack_u32x2(3, 23), 0, 6])
    }

    #[test]
    fn refused_queries_warn_unless_fixed() {
        let e = [query(1, 0, 5, 0), window(2, 60, 0, 23, 0)];
        let v = upscaler_jitter_path(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("uninitialised jitter 5 times"), "{}", v[0].title);
        let e = [query(1, 1, 5, 5), window(2, 60, 0, 23, 0)];
        let v = upscaler_jitter_path(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("by us (auto)"), "{}", v[0].title);
    }

    #[test]
    fn jitter_not_fed_as_queried_warns() {
        let mut w = window(2, 60, 0, 23, 0);
        w.p[2] = pack_u16x4(20, 0, 0, 23);
        let e = [query(1, 0, 0, 0), w];
        let v = upscaler_jitter_path(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("not the one fed"), "{}", v[0].title);
    }

    #[test]
    fn title_own_sequence_is_said() {
        let e = [window(1, 60, 0, 23, 1), window(2, 60, 0, 23, 1)];
        let v = upscaler_jitter_path(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("title uses its own sequence"), "{}", v[0].title);
    }

    fn burst(no: u16, sign: f64, value: impl Fn(i64) -> [f64; 2]) -> Vec<EventRec> {
        (0..16)
            .map(|k| {
                let s = |j: i64| {
                    let i = k * 4 + j;
                    let o = value(i);
                    pack_u16x4(q(sign * o[0]), q(sign * o[1]), (i % 23) as u64, i as u64)
                };
                ev(100 + k as u64, EventKind::UpscalerJitterSample, no, [s(0), s(1), s(2), s(3)])
            })
            .collect()
    }

    #[test]
    fn sequence_matches_halton_either_sign() {
        let e = burst(1, 1.0, |i| offset(i % 23));
        let v = upscaler_jitter_sequence(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("64 of 64 match") && v[0].title.contains("sign +") && v[0].title.contains("period 23"), "{}", v[0].title);
        let e = burst(2, -1.0, |i| offset(i % 23));
        let v = upscaler_jitter_sequence(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("sign -"), "{}", v[0].title);
        let e = burst(3, 1.0, |_| [0.1, 0.2]);
        assert_eq!(upscaler_jitter_sequence(&view(&e))[0].severity, Severity::Warning);
    }

    #[test]
    fn halton_values() {
        assert_eq!(offset(0), [0.0, -0.5 + 1.0 / 3.0]);
        assert!((offset(1)[0] + 0.25).abs() < 1e-12);
    }
}
