//! Process stalls (2026-12-18): stretches where no thread of ours ran
//! (Stall events from the gap watcher, or frames whose `stall_us` is large),
//! merged when close, with what was going on around them to grade the cause.
//! [`stall_spans`] is public for the hitch detectors: a stall overrides any
//! other cause of a hitch frame inside it.

use super::history::{Second, mb};
use super::{Severity, Step, Verdict, View};
use crate::schema::{Col, EventKind};

/// A frame's `stall_us` from this much counts as a stall (no event needed).
pub const FRAME_STALL_US: u64 = 100_000;
/// Stalls closer than this are one span.
pub const MERGE_US: u64 = 2_000_000;
/// A span from this long gets a verdict.
pub const VERDICT_US: u64 = 250_000;

/// One stretch where the process stood still.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StallSpan {
    pub start_us: u64,
    pub end_us: u64,
    /// The stalled time inside (sum of the gaps).
    pub gap_us: u64,
    /// The longest single gap.
    pub longest_us: u64,
    /// Threads the watcher saw stopped (most of any event; 0 = unknown).
    pub threads: u64,
    /// Stall event ids.
    pub events: Vec<u64>,
    /// Frames ending inside it.
    pub first_frame: u64,
    pub last_frame: u64,
}

/// Every stall in the view, merged, in time order.
pub fn stall_spans(view: &View<'_>) -> Vec<StallSpan> {
    // (start, end, gap, threads, event id)
    let mut raw: Vec<(u64, u64, u64, u64, u64)> = view
        .events_of(EventKind::Stall)
        .filter(|e| e.p[0] > 0)
        .map(|e| (e.us.saturating_sub(e.p[0]), e.us, e.p[0], e.p[1], e.id))
        .collect();
    let from_events = raw.clone();
    for f in view.frames {
        let st = f.get(Col::StallUs);
        if st < FRAME_STALL_US {
            continue;
        }
        let end = f.time_us();
        let start = end.saturating_sub(f.get(Col::FrameUs).max(st));
        // Already told by an event: skip.
        if from_events.iter().any(|r| r.0 < end && start < r.1) {
            continue;
        }
        raw.push((end.saturating_sub(st), end, st, 0, 0));
    }
    raw.sort_by_key(|r| r.0);
    let mut out: Vec<StallSpan> = Vec::new();
    for (start, end, gap, threads, id) in raw {
        match out.last_mut() {
            Some(s) if start <= s.end_us + MERGE_US => {
                s.end_us = s.end_us.max(end);
                s.gap_us += gap;
                s.longest_us = s.longest_us.max(gap);
                s.threads = s.threads.max(threads);
                if id != 0 {
                    s.events.push(id);
                }
            }
            _ => out.push(StallSpan {
                start_us: start,
                end_us: end,
                gap_us: gap,
                longest_us: gap,
                threads,
                events: if id != 0 { vec![id] } else { Vec::new() },
                ..StallSpan::default()
            }),
        }
    }
    for s in &mut out {
        // Frames ending inside, or the first after it.
        let a = view.frames.partition_point(|f| f.time_us() < s.start_us);
        let b = view.frames.partition_point(|f| f.time_us() <= s.end_us);
        let last = if b > a { b - 1 } else { a.min(view.frames.len().saturating_sub(1)) };
        if let (Some(fa), Some(fb)) = (view.frames.get(a.min(last)), view.frames.get(last)) {
            s.first_frame = fa.frame();
            s.last_frame = fb.frame();
        }
    }
    out
}

/// What was going on around a span (the seconds from 5 s before to 2 s after).
fn around<'a>(h: &'a [Second], s: &StallSpan) -> &'a [Second] {
    let lo = s.start_us.saturating_sub(5_000_000) / 1_000_000;
    let hi = (s.end_us + 2_000_000) / 1_000_000;
    let a = h.partition_point(|x| x.sec < lo);
    let b = h.partition_point(|x| x.sec <= hi);
    &h[a..b.max(a)]
}

/// One verdict a stall span of [`VERDICT_US`] or more.
pub fn process_stall(view: &View<'_>) -> Vec<Verdict> {
    let mut out = Vec::new();
    let h = view.history;
    let have_pager = h.iter().any(|x| x.pager_commits > 0);
    let have_ram = h.iter().any(|x| x.ram_max > 0);
    for sp in stall_spans(view) {
        if sp.gap_us < VERDICT_US {
            continue;
        }
        let near = around(h, &sp);
        let ram = near.iter().map(|x| x.ram_max).max().unwrap_or(0);
        let ram_before = near.first().map_or(0, |x| x.ram_max);
        let pager: u64 = near.iter().map(|x| x.pager_commits).sum();
        let faults: u64 = near.iter().map(|x| x.storage_faults).sum();
        let sev = if sp.gap_us >= 5_000_000 {
            Severity::Critical
        } else if sp.gap_us >= 1_000_000 {
            Severity::Problem
        } else {
            Severity::Warning
        };
        let mut v = Verdict::new(sev, format!("The whole game froze for {:.2} s (no thread ran)", sp.gap_us as f64 / 1e6));
        v.what = format!(
            "From {:.1} s to {:.1} s the process stood still {:.0} ms in all (longest gap {:.0} ms{}), frames {}-{}.",
            sp.start_us as f64 / 1e6,
            sp.end_us as f64 / 1e6,
            sp.gap_us as f64 / 1e3,
            sp.longest_us as f64 / 1e3,
            if sp.threads > 0 { format!(", {} threads seen stopped", sp.threads) } else { String::new() },
            sp.first_frame,
            sp.last_frame
        );
        let mut steps = Vec::new();
        // (A RAM step around the freeze, not RAM over the 16 GB target: the
        // target is ours, not the PC's limit, and being over it says nothing
        // of paging; 2026-12-18.)
        if have_ram && ram > ram_before + (1 << 30) {
            v.cause = format!(
                "a burst of memory: the process's RAM grew from {} MB to {} MB around it{}; Windows finding the pages can stop the process",
                mb(ram_before),
                mb(ram),
                if pager > 0 { format!(", {pager} pager commits") } else { String::new() }
            );
            v.confidence = 0.5;
            v.next.push("press F4 at the next freeze to keep a case; see the memory targets verdict; close other programs".into());
        } else if pager >= 64 {
            v.cause = format!("memory commits by the title's pager ({pager} around it) while Windows found the pages");
            v.confidence = 0.45;
            v.next.push("press F4 at the next freeze to keep a case with the pager's commits".into());
        } else if faults > 0 {
            v.cause = format!("storage: {faults} of the title's storage requests went wrong around it");
            v.confidence = 0.4;
            v.next.push("check the drive the game is on (free space, other reads); see the log's storage lines".into());
        } else {
            v.cause = "the process was stopped from outside: Windows (paging, a driver), another program (antivirus scan, overlay) or a debugger".into();
            v.confidence = 0.3;
            v.next.push("look at Windows' event log at that time; run with other overlays off".into());
        }
        if !have_pager {
            v.missing.push("pager_commits never recorded".into());
        }
        if !have_ram {
            v.missing.push("ram_private never recorded".into());
        }
        if sp.events.is_empty() {
            v.missing.push("no Stall event (found from the frames' stall_us only): threads unknown".into());
        }
        steps.push(Step { us: sp.start_us, frame: sp.first_frame, text: "the process stopped".into() });
        steps.push(Step { us: sp.end_us, frame: sp.last_frame, text: "running again".into() });
        v.steps = steps;
        v.frames = (sp.first_frame, sp.last_frame);
        v.us = (sp.start_us, sp.end_us);
        v.events = sp.events.clone();
        v.key = format!("process_stall:{}", sp.start_us / 1_000_000);
        out.push(v);
    }
    out
}
