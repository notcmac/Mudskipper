//! Lane idle2-copy (2026-12-23, the idle-2 plan's lane 1): the copy boundary,
//! from the CMAC engine's events 940-944.
//! - `copyback_tail` (`copy_boundary`, 940, `CMAC_CARD_TIMES` windows): what
//!   the boundary after the copies back costs against any other submission
//!   boundary, with and without a wait for the copy queue, and inside its
//!   submission: whether the extra cost follows the copy-back list itself
//!   (its copies run past its end: mechanism A) or the wait (H2).
//! - `copy_latency_late` (`copy_latency`, 941): the copy queue finishing late
//!   (p90 over 1 ms from the fence's signal: H1, the bad state), else how many
//!   waits a 250 µs poll would have saved (`CMAC_AMD_COPY_POLL`'s hit rate).
//! - `copy_wait_sites` (`copy_wait_sites`, 942): where submissions are put
//!   behind the copy queue, and the poll's hits and misses.
//! - `copyback_bytes` (`copyback_bytes`, 943): the copies back a frame.
//! - `budget_quiet` (`budget_quiet`, 944): clamped lists' budget copies back
//!   and those `CMAC_AMD_BUDGET_QUIET` left out.

use super::{Severity, Verdict, View};
use crate::payload::{unpack_u16x4, unpack_u32x2};
use crate::schema::{EventKind, EventRec};

/// A boundary after the copies back costing more than this (µs) is a slow tail.
pub const SLOW_TAIL_US: f64 = 150.0;
/// The copy queue's p90 from signal to done over this (µs) is late (H1).
pub const LATE_P90_US: u64 = 1000;
/// Misses over this share of the polls: the budget is too short or the copy queue is late.
pub const POLL_MISS_SHARE: f64 = 0.5;
/// `aux` bits of 941-944 (the GPU crate's `host::copylane::aux_of`).
pub const AUX_FRAMES: u16 = 0x0fff;
pub const AUX_ORDER: u16 = 1 << 12;
pub const AUX_POLL: u16 = 1 << 13;
pub const AUX_QUIET: u16 = 1 << 14;
pub const AUX_AMD: u16 = 1 << 15;
/// Events a verdict cites.
const CITED: usize = 6;

/// The frames of a 941-944 window.
fn frames_of(e: &EventRec) -> u64 {
    u64::from(e.aux & AUX_FRAMES).max(1)
}

/// `copy_boundary`'s eight parts as (µs a frame, stretches ×10 a frame).
fn parts(e: &EventRec) -> [(u64, u64); 8] {
    std::array::from_fn(|i| {
        let w = unpack_u16x4(e.p[i / 2]);
        let k = (i % 2) * 2;
        (w[k], w[k + 1])
    })
}

/// Frame-weighted sums of `copy_boundary`'s parts over `windows`: (µs, stretches) a frame ×
/// frames, and the frames.
fn summed(windows: &[&EventRec]) -> ([(f64, f64); 8], f64) {
    let mut s = [(0.0, 0.0); 8];
    let mut frames = 0.0;
    for e in windows {
        let f = f64::from(e.aux).max(1.0);
        frames += f;
        for (i, (us, x10)) in parts(e).into_iter().enumerate() {
            s[i].0 += us as f64 * f;
            s[i].1 += x10 as f64 / 10.0 * f;
        }
    }
    (s, frames)
}

/// µs a stretch of a summed part; `None` with under a tenth of a stretch a frame.
fn each(part: (f64, f64), frames: f64) -> Option<f64> {
    (part.1 / frames.max(1.0) >= 0.1).then(|| part.0 / part.1.max(1e-9))
}

/// What the parts say of the extra cost after the copies back. Pure.
pub fn tail_reading(cb_wait: Option<f64>, cb_nowait: Option<f64>, cb_inside: Option<f64>, other: Option<f64>) -> &'static str {
    let Some(other) = other else { return "undecided: no other submission boundary to compare with" };
    let extra = |v: Option<f64>| v.is_some_and(|v| v > 2.0 * other && v - other > 20.0);
    let plain = |v: Option<f64>| v.is_some_and(|v| v <= 1.3 * other + 10.0);
    if extra(cb_inside) || extra(cb_nowait) {
        "the extra cost follows the copy-back list itself, with no wait for the copy queue behind it (mechanism A: \
         its copies run past its end): reorder or gather the copies back (CMAC_AMD_COPYBACK_ORDER)"
    } else if extra(cb_wait) && (plain(cb_nowait) || plain(cb_inside)) {
        "the extra cost follows the wait for the copy queue, not the copy-back list (H2): a bounded poll can remove \
         it (CMAC_AMD_COPY_POLL)"
    } else if extra(cb_wait) {
        "the boundary after the copies back costs more, and every one of them has a wait: undecided between the list \
         and the wait (run CMAC_COPYBACK_GROUPS=1 off and on)"
    } else {
        "no extra cost after the copies back"
    }
}

/// One verdict over the run's `copy_boundary` windows.
pub fn copyback_tail(view: &View<'_>) -> Vec<Verdict> {
    let windows: Vec<&EventRec> = view.events_of(EventKind::CopyBoundary).collect();
    if windows.is_empty() {
        return Vec::new();
    }
    let (s, frames) = summed(&windows);
    let e = |i: usize| each(s[i], frames);
    let (cb_wait, cb_nowait, cb_inside, rb, other) = (e(0), e(1), e(2), e(3), e(4));
    // The boundary after the copies back, whichever: its cost a stretch.
    let cb_any = each((s[0].0 + s[1].0, s[0].1 + s[1].1), frames);
    let slow = cb_any.is_some_and(|us| us > SLOW_TAIL_US);
    let said = |v: Option<f64>| v.map_or("-".to_owned(), |v| format!("{v:.0} µs"));
    let mut v = Verdict::new(
        if slow { Severity::Warning } else { Severity::Info },
        format!(
            "copy-back boundary: {} a boundary after the copies back (with a copy wait {}, none {}, inside {}), {} after \
             any other list",
            said(cb_any),
            said(cb_wait),
            said(cb_nowait),
            said(cb_inside),
            said(other)
        ),
    );
    let per = |i: usize| format!("{:.3} ms in {:.1}", s[i].0 / frames / 1000.0, s[i].1 / frames);
    v.what = format!(
        "Over {frames:.0} frames in {} CMAC_CARD_TIMES windows, a frame: after the copies back at a submission with a \
         copy wait {}, with none {}, inside their submission {}; after the read-backs of the timestamps {} ({}); after \
         any other list {}; after the present's copy {}; inside a submission at a later call {}, inside one call {}.",
        windows.len(),
        per(0),
        per(1),
        per(2),
        per(3),
        said(rb),
        per(4),
        per(5),
        per(6),
        per(7)
    );
    v.cause = tail_reading(cb_wait, cb_nowait, cb_inside, other).into();
    if slow {
        v.cause = format!(
            "{} ; over {SLOW_TAIL_US:.0} µs a boundary is the slow state (healthy about 70 µs)",
            v.cause
        );
    }
    v.confidence = 0.6;
    v.frames = (u64::from(windows[0].frame), u64::from(windows[windows.len() - 1].frame));
    v.us = (windows[0].us, windows[windows.len() - 1].us);
    v.events = windows.iter().map(|e| e.id).take(CITED).collect();
    v.key = "speed:copy_boundary:tail".into();
    vec![v]
}

/// One verdict over the run's `copy_latency` windows.
pub fn copy_latency_late(view: &View<'_>) -> Vec<Verdict> {
    let windows: Vec<&EventRec> = view.events_of(EventKind::CopyLatency).collect();
    if windows.is_empty() {
        return Vec::new();
    }
    let frames: u64 = windows.iter().map(|e| frames_of(e)).sum();
    let avg = |word: usize, k: usize| {
        windows.iter().map(|e| unpack_u16x4(e.p[word])[k] * frames_of(e)).sum::<u64>() as f64 / frames as f64 / 10.0
    };
    let bins = [avg(0, 0), avg(0, 1), avg(0, 2), avg(0, 3), avg(1, 0)];
    let (reached, lost) = (avg(1, 1), avg(1, 2));
    let waits: f64 = bins.iter().sum();
    let within_poll = (bins[0] + bins[1]) / waits.max(1e-9);
    let late: Vec<&&EventRec> = windows.iter().filter(|e| unpack_u32x2(e.p[2])[1] > LATE_P90_US).collect();
    let worst_p90 = windows.iter().map(|e| unpack_u32x2(e.p[2])[1]).max().unwrap_or(0);
    let lead = windows.iter().map(|e| unpack_u32x2(e.p[2])[0] * frames_of(e)).sum::<u64>() / frames.max(1);
    let mut v = Verdict::new(
        if late.is_empty() { Severity::Info } else { Severity::Warning },
        if late.is_empty() {
            format!(
                "copy latency: {:.0}% of {waits:.1} waits a frame done within 250 µs of the wait (a poll's hit rate)",
                within_poll * 100.0
            )
        } else {
            format!(
                "copy queue late in {} of {} windows: p90 {:.2} ms from signal to done",
                late.len(),
                windows.len(),
                worst_p90 as f64 / 1000.0
            )
        },
    );
    v.what = format!(
        "Over {frames} frames in {} windows, a frame: waits done under 100 µs after the wait {:.1}, 250 {:.1}, 500 {:.1}, \
         1 ms {:.1}, later {:.1}; reached with no wait {reached:.1}; not seen in 1 s {lost:.1}; {lead} µs from signal to \
         wait on average; the worst window's p90 signal to done {worst_p90} µs (times include the waiting thread's wake).",
        windows.len(),
        bins[0],
        bins[1],
        bins[2],
        bins[3],
        bins[4]
    );
    v.cause = if late.is_empty() {
        "the copy queue finishes soon after the wait: a wait placed costs its fixed price, not copy time (H2)".into()
    } else {
        "the copy queue is still copying when the graphics queue would reach the wait (H1, the bad state)".into()
    };
    if within_poll >= 0.7 {
        v.next.push("CMAC_AMD_COPY_POLL=1 off and on (standing, CMAC_CARD_TIMES): most waits would be skipped".into());
    }
    v.confidence = 0.6;
    v.frames = (u64::from(windows[0].frame), u64::from(windows[windows.len() - 1].frame));
    v.us = (windows[0].us, windows[windows.len() - 1].us);
    v.events = late.iter().map(|e| e.id).take(CITED).collect();
    v.key = "speed:copy_boundary:latency".into();
    vec![v]
}

const SITE_NAMES: [&str; 6] =
    ["the title's", "card compare", "tile mappings", "tile unmaps", "present copy", "waited at once and others"];

/// One verdict over the run's `copy_wait_sites` windows.
pub fn copy_wait_sites(view: &View<'_>) -> Vec<Verdict> {
    let windows: Vec<&EventRec> = view.events_of(EventKind::CopyWaitSites).collect();
    if windows.is_empty() {
        return Vec::new();
    }
    let frames: u64 = windows.iter().map(|e| frames_of(e)).sum();
    let avg = |word: usize, k: usize| {
        windows.iter().map(|e| unpack_u16x4(e.p[word])[k] * frames_of(e)).sum::<u64>() as f64 / frames as f64 / 10.0
    };
    let placed = [avg(0, 0), avg(0, 1), avg(0, 2), avg(0, 3), avg(1, 0), avg(1, 1)];
    let waited = [avg(2, 0), avg(2, 1), avg(2, 2), avg(2, 3), avg(3, 0), avg(3, 1)];
    let (hits, misses, guarded) = (avg(1, 2), avg(1, 3), avg(3, 2));
    let spun = windows.iter().map(|e| unpack_u16x4(e.p[3])[3] * frames_of(e)).sum::<u64>() as f64 / frames as f64;
    let polled = hits + misses;
    let missing = polled > 0.0 && misses / polled > POLL_MISS_SHARE;
    let sites: Vec<String> = (0..6)
        .filter(|&i| placed[i] > 0.0)
        .map(|i| format!("{} {:.1} ({:.1} waited)", SITE_NAMES[i], placed[i], waited[i]))
        .collect();
    let mut v = Verdict::new(
        if missing { Severity::Warning } else { Severity::Info },
        format!(
            "copy waits by place: {:.1} a frame put behind the copy queue, {:.1} waited; poll hits {hits:.2}, misses \
             {misses:.2}",
            placed.iter().sum::<f64>(),
            waited.iter().sum::<f64>()
        ),
    );
    v.what = format!(
        "Over {frames} frames in {} windows ({} with CMAC_AMD_COPY_POLL on), a frame by place: {}; polls left out by a \
         guard {guarded:.2}; {spun:.0} µs spun.",
        windows.len(),
        windows.iter().filter(|e| e.aux & AUX_POLL != 0).count(),
        sites.join(", ")
    );
    v.cause = if missing {
        "most polls ran out of budget: the copies take longer than 250 µs after the signal (large sends, or H1)".into()
    } else if polled > 0.0 {
        "the poll saw the copy fence pass before the wait: those submissions had no wait on the queue".into()
    } else {
        "counts only (CMAC_AMD_COPY_POLL off or not on an AMD card)".into()
    };
    v.confidence = 0.8;
    v.frames = (u64::from(windows[0].frame), u64::from(windows[windows.len() - 1].frame));
    v.us = (windows[0].us, windows[windows.len() - 1].us);
    v.key = "speed:copy_boundary:sites".into();
    vec![v]
}

/// One verdict over the run's `copyback_bytes` windows.
pub fn copyback_bytes(view: &View<'_>) -> Vec<Verdict> {
    let windows: Vec<&EventRec> = view.events_of(EventKind::CopybackBytes).collect();
    if windows.is_empty() {
        return Vec::new();
    }
    let frames: u64 = windows.iter().map(|e| frames_of(e)).sum();
    let tenths = |word: usize, half: usize| {
        windows.iter().map(|e| unpack_u32x2(e.p[word])[half] * frames_of(e)).sum::<u64>() as f64 / frames as f64 / 10.0
    };
    let bytes = |word: usize| windows.iter().map(|e| e.p[word] * frames_of(e)).sum::<u64>() as f64 / frames as f64;
    let (lists, textures, objects, ranges) = (tenths(0, 0), tenths(0, 1), tenths(2, 0), tenths(2, 1));
    let (tex_kb, obj_kb) = (bytes(1) / 1024.0, bytes(3) / 1024.0);
    let mut v = Verdict::new(
        Severity::Info,
        format!(
            "copies back: {lists:.1} lists a frame, {:.0} KB ({textures:.1} texture copies {tex_kb:.0} KB, {objects:.1} \
             object copies {obj_kb:.0} KB)",
            tex_kb + obj_kb
        ),
    );
    v.what = format!(
        "Over {frames} frames in {} windows ({} with CMAC_AMD_COPYBACK_ORDER on): {lists:.1} copy-back lists, \
         {textures:.1} texture copies ({tex_kb:.1} KB), {objects:.1} readback object copies in {ranges:.1} ranges \
         ({obj_kb:.1} KB) a frame.",
        windows.len(),
        windows.iter().filter(|e| e.aux & AUX_ORDER != 0).count()
    );
    v.cause = if (tex_kb + obj_kb) / lists.max(0.1) < 512.0 {
        "small copies a list (under 0.5 MB): bus time cannot explain a tail of tens of µs; the cost is per boundary \
         (favours reordering, CMAC_AMD_COPYBACK_ORDER)"
            .into()
    } else {
        "large copies a list: the bus time may be the tail".into()
    };
    v.confidence = 0.7;
    v.frames = (u64::from(windows[0].frame), u64::from(windows[windows.len() - 1].frame));
    v.us = (windows[0].us, windows[windows.len() - 1].us);
    v.key = "speed:copy_boundary:copyback_bytes".into();
    vec![v]
}

/// One verdict over the run's `budget_quiet` windows.
pub fn budget_quiet(view: &View<'_>) -> Vec<Verdict> {
    let windows: Vec<&EventRec> = view.events_of(EventKind::BudgetQuiet).collect();
    if windows.is_empty() {
        return Vec::new();
    }
    let frames: u64 = windows.iter().map(|e| e.p[2].max(1)).sum();
    let avg = |word: usize| windows.iter().map(|e| e.p[word] * e.p[2].max(1)).sum::<u64>() as f64 / frames as f64 / 10.0;
    let (closes, quiet) = (avg(0), avg(1));
    let mut v = Verdict::new(
        Severity::Info,
        format!("clamped lists' budget copies back: {closes:.1} a frame, {quiet:.1} left out (CMAC_AMD_BUDGET_QUIET)"),
    );
    v.what = format!(
        "Over {frames} frames in {} windows ({} with the switch on): lists closed with a clamped indirect budget \
         {closes:.2} a frame, their 40-byte copy back and two transitions left out {quiet:.2}.",
        windows.len(),
        windows.iter().filter(|e| e.aux & AUX_QUIET != 0).count()
    );
    v.cause = "each left out removes a drain at a list's end; the notes fed only debug lines".into();
    v.confidence = 0.8;
    v.frames = (u64::from(windows[0].frame), u64::from(windows[windows.len() - 1].frame));
    v.us = (windows[0].us, windows[windows.len() - 1].us);
    v.key = "speed:copy_boundary:budget_quiet".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;
    use crate::payload::{pack_u16x4, pack_u32x2};

    fn rec(id: u64, kind: EventKind, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id, us: id * 1000, frame: id as u32, kind: kind as u16, aux, text: 0, p, ..Default::default() }
    }

    fn view(e: &[EventRec]) -> View<'_> {
        View { frames: &[], events: e, history: &[], source: Source::None, online: false }
    }

    #[test]
    fn the_tail_is_read_from_the_parts() {
        let a = tail_reading(Some(72.0), Some(70.0), None, Some(25.0));
        assert!(a.contains("mechanism A"), "{a}");
        let h2 = tail_reading(Some(72.0), Some(28.0), None, Some(25.0));
        assert!(h2.contains("H2"), "{h2}");
        let both = tail_reading(Some(72.0), None, None, Some(25.0));
        assert!(both.contains("undecided between"), "{both}");
        assert!(tail_reading(Some(30.0), None, None, Some(25.0)).contains("no extra"));
        assert!(tail_reading(Some(30.0), None, None, None).starts_with("undecided"));
    }

    #[test]
    fn a_boundary_window_gives_its_costs() {
        // 100 frames: after copies back with a wait 433 µs in 6.0, none 0; other 70 in 2.4; present 88 in 1.0.
        let e = [rec(
            1,
            EventKind::CopyBoundary,
            100,
            [pack_u16x4(433, 60, 0, 0), pack_u16x4(0, 0, 0, 0), pack_u16x4(70, 24, 88, 10), pack_u16x4(20, 40, 1000, 1800)],
        )];
        let v = copyback_tail(&view(&e));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("72 µs a boundary after the copies back"), "{}", v[0].title);
        assert!(v[0].title.contains("29 µs after any other list"), "{}", v[0].title);
        assert!(v[0].cause.contains("undecided between"), "{}", v[0].cause);
        // A slow window warns.
        let slow = [rec(2, EventKind::CopyBoundary, 100, [pack_u16x4(1700, 69, 0, 0), 0, pack_u16x4(70, 24, 0, 0), 0])];
        assert_eq!(copyback_tail(&view(&slow))[0].severity, Severity::Warning);
        assert!(copyback_tail(&view(&[])).is_empty());
    }

    #[test]
    fn latency_windows_give_the_poll_hit_rate_or_the_late_state() {
        let ok = rec(
            1,
            EventKind::CopyLatency,
            100,
            [pack_u16x4(60, 20, 5, 3), pack_u16x4(2, 1, 0, 0), pack_u32x2(180, 700), pack_u32x2(8800, 25_000)],
        );
        let v = copy_latency_late(&view(&[ok]));
        assert_eq!(v[0].severity, Severity::Info);
        // (6.0 + 2.0) / 9.0 waits.
        assert!(v[0].title.contains("89% of 9.0 waits"), "{}", v[0].title);
        assert!(!v[0].next.is_empty());
        let late = rec(2, EventKind::CopyLatency, 100, [0, pack_u16x4(70, 0, 0, 0), pack_u32x2(180, 2500), 0]);
        let v = copy_latency_late(&view(&[ok, late]));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("1 of 2 windows: p90 2.50 ms"), "{}", v[0].title);
    }

    #[test]
    fn sites_count_by_place_and_warn_on_misses() {
        let counts = rec(
            1,
            EventKind::CopyWaitSites,
            100,
            [pack_u16x4(79, 3, 1, 0), pack_u16x4(10, 0, 0, 0), pack_u16x4(75, 3, 1, 0), pack_u16x4(10, 0, 0, 0)],
        );
        let v = copy_wait_sites(&view(&[counts]));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("9.3 a frame put behind the copy queue, 8.9 waited"), "{}", v[0].title);
        assert!(v[0].cause.starts_with("counts only"));
        let missing = rec(
            2,
            EventKind::CopyWaitSites,
            100 | AUX_POLL | AUX_AMD,
            [pack_u16x4(79, 0, 0, 0), pack_u16x4(10, 0, 10, 60), pack_u16x4(70, 0, 0, 0), pack_u16x4(10, 0, 0, 1500)],
        );
        assert_eq!(copy_wait_sites(&view(&[missing]))[0].severity, Severity::Warning);
    }

    #[test]
    fn copies_back_and_budgets_are_said() {
        let e = rec(1, EventKind::CopybackBytes, 100 | AUX_ORDER, [pack_u32x2(60, 30), 30_720, pack_u32x2(20, 40), 10_240]);
        let v = copyback_bytes(&view(&[e]));
        assert!(v[0].title.contains("6.0 lists a frame, 40 KB"), "{}", v[0].title);
        assert!(v[0].what.contains("1 with CMAC_AMD_COPYBACK_ORDER on"), "{}", v[0].what);
        assert!(v[0].cause.starts_with("small copies"), "{}", v[0].cause);
        let b = rec(2, EventKind::BudgetQuiet, AUX_QUIET, [50, 50, 100, 0]);
        let v = budget_quiet(&view(&[b]));
        assert!(v[0].title.contains("5.0 a frame, 5.0 left out"), "{}", v[0].title);
    }
}
