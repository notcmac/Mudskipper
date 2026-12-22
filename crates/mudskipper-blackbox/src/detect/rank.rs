//! Verdicts merged and ranked for the report (2026-12-18). The first real
//! run's report listed 151 verdicts: the online detectors' repeats of what
//! the whole-run pass found (stale_texture twice), one "Flat black blocks"
//! verdict per episode of image anomalies, and the run-long targets (VRAM
//! over 12 GB) among the moment's problems. [`consolidate`]:
//!
//! - drops online verdicts of a detector the whole-run pass also reported,
//!   and keeps one per detector of the rest (the count in its title);
//! - merges image anomaly episodes into one verdict per kind (the count,
//!   the most likely causes first, the top frames as steps);
//! - merges verdicts of one key;
//! - ranks: severity, then moments before run-long states ([`steady`]), then
//!   confidence, then time.
//!
//! The report shows the first [`TOP`] and folds the rest.

use super::{Severity, Step, Verdict};
use std::collections::BTreeMap;

/// Verdicts shown open at the top of the report.
pub const TOP: usize = 10;

/// Detectors whose verdicts are a state over the run (a target missed, a
/// stand-in held for minutes), not a moment: they rank after the moments of
/// their severity and never title an F4 case.
pub fn steady(v: &Verdict) -> bool {
    matches!(v.detector, "memory_targets" | "stand_in_long")
}

/// The image detector's id.
const IMAGE: u16 = 50;

/// Merged and ranked (see the module's text).
pub fn consolidate(all: Vec<Verdict>) -> Vec<Verdict> {
    let (online, offline): (Vec<Verdict>, Vec<Verdict>) = all.into_iter().partition(|v| v.key.starts_with("online-"));
    let mut out: Vec<Verdict> = Vec::new();
    // One per key.
    let mut by_key: BTreeMap<String, usize> = BTreeMap::new();
    for v in offline {
        match by_key.get(&v.key) {
            Some(&i) => absorb(&mut out[i], &v),
            None => {
                by_key.insert(v.key.clone(), out.len());
                out.push(v);
            }
        }
    }
    // Online ones: not for detectors the whole run reported; one per detector.
    let mut online_by: BTreeMap<u16, (Verdict, usize)> = BTreeMap::new();
    for v in online {
        if out.iter().any(|o| o.detector_id == v.detector_id) {
            continue;
        }
        let e = online_by.entry(v.detector_id).or_insert_with(|| (v.clone(), 0));
        e.1 += 1;
        if e.1 > 1 {
            absorb(&mut e.0, &v);
        }
    }
    for (_, (mut v, n)) in online_by {
        if n > 1 {
            v.title = format!("{} (recorded {n} times while running)", v.title);
        }
        out.push(v);
    }
    // Image anomaly episodes: one verdict per kind.
    let (images, mut rest): (Vec<Verdict>, Vec<Verdict>) = out.into_iter().partition(|v| v.detector_id == IMAGE && !v.key.starts_with("online-"));
    let mut kinds: BTreeMap<String, Vec<Verdict>> = BTreeMap::new();
    for v in images {
        kinds.entry(v.title.clone()).or_default().push(v);
    }
    for (_, eps) in kinds {
        rest.push(group(eps));
    }
    rest.sort_by(|a, b| {
        b.severity
            .cmp(&a.severity)
            .then(steady(a).cmp(&steady(b)))
            .then(b.confidence.total_cmp(&a.confidence))
            .then(a.us.0.cmp(&b.us.0))
    });
    rest
}

/// `v` takes in `o`: the span, the worst severity, the events.
fn absorb(v: &mut Verdict, o: &Verdict) {
    v.severity = v.severity.max(o.severity);
    v.frames = (v.frames.0.min(o.frames.0), v.frames.1.max(o.frames.1));
    v.us = (v.us.0.min(o.us.0), v.us.1.max(o.us.1));
    for e in &o.events {
        if v.events.len() < 40 && !v.events.contains(e) {
            v.events.push(*e);
        }
    }
}

/// Image anomaly episodes of one kind as one verdict.
fn group(mut eps: Vec<Verdict>) -> Verdict {
    if eps.len() == 1 {
        let mut v = eps.pop().expect("one");
        v.key = format!("image:{}", v.title);
        return v;
    }
    eps.sort_by(|a, b| b.confidence.total_cmp(&a.confidence).then(a.frames.0.cmp(&b.frames.0)));
    let n = eps.len();
    let mut v = eps[0].clone();
    let top: Vec<String> = eps.iter().take(5).map(|e| e.frames.0.to_string()).collect();
    v.title = format!("{} ({n} times; top frames {})", eps[0].title, top.join(", "));
    // Causes by how often they were the likely one.
    let mut causes: BTreeMap<&str, usize> = BTreeMap::new();
    for e in &eps {
        *causes.entry(e.cause.as_str()).or_default() += 1;
    }
    let mut causes: Vec<(&str, usize)> = causes.into_iter().collect();
    causes.sort_by_key(|c| std::cmp::Reverse(c.1));
    v.what = format!(
        "{n} episodes between frames {} and {}. The most likely causes: {}.",
        eps.iter().map(|e| e.frames.0).min().unwrap_or(0),
        eps.iter().map(|e| e.frames.1).max().unwrap_or(0),
        causes.iter().take(3).map(|(c, k)| format!("{c} ({k}×)")).collect::<Vec<_>>().join("; ")
    );
    v.steps = eps
        .iter()
        .take(8)
        .map(|e| Step { us: e.us.0, frame: e.frames.0, text: format!("frames {}-{}: {} ({:.0}%)", e.frames.0, e.frames.1, e.cause, e.confidence * 100.0) })
        .collect();
    v.steps.sort_by_key(|s| s.us);
    v.events.clear();
    for e in &eps[1..] {
        absorb(&mut v, e);
    }
    for e in eps.iter().take(8) {
        v.events.extend(e.events.iter().take(5));
    }
    v.events.dedup();
    v.severity = eps.iter().map(|e| e.severity).max().unwrap_or(Severity::Warning);
    v.key = format!("image:{}", eps[0].title);
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn verdict(detector: &'static str, id: u16, sev: Severity, title: &str, key: &str, first: u64) -> Verdict {
        Verdict {
            detector,
            detector_id: id,
            severity: sev,
            title: title.into(),
            key: key.into(),
            frames: (first, first + 2),
            us: (first * 16_000, first * 16_000 + 32_000),
            confidence: 0.5,
            events: vec![first],
            ..Verdict::default()
        }
    }

    #[test]
    fn duplicates_merge_and_moments_rank_before_states() {
        let mut v = vec![
            verdict("memory_targets", 2, Severity::Problem, "VRAM use went over the 12 GB target", "memory:vram_target", 100),
            verdict("stale_texture", 31, Severity::Problem, "Old bytes …", "texture:stale", 50),
            // The online detector's repeats of it and of another.
            verdict("stale_texture", 31, Severity::Problem, "[problem] stale_texture: …", "online-31-16415", 16415),
            verdict("process_stall", 10, Severity::Warning, "stall", "online-10-5", 5),
            verdict("process_stall", 10, Severity::Warning, "stall", "online-10-900", 900),
        ];
        for f in [200, 400, 600] {
            v.push(verdict("image_anomaly", 50, Severity::Problem, "Flat black blocks flashed on screen", &format!("image:black:{f}"), f));
        }
        v.push(verdict("image_anomaly", 50, Severity::Problem, "Parts of the picture flashed wrong for a few frames", "image:blip:300", 300));
        let out = consolidate(v);
        let titles: Vec<&str> = out.iter().map(|v| v.title.as_str()).collect();
        assert_eq!(out.len(), 5, "{titles:?}");
        assert_eq!(out.iter().filter(|v| v.detector == "stale_texture").count(), 1);
        let black = out.iter().find(|v| v.title.starts_with("Flat black")).unwrap();
        assert!(black.title.contains("3 times"), "{}", black.title);
        assert_eq!(black.frames, (200, 602));
        assert!(out.iter().any(|v| v.title == "stall (recorded 2 times while running)"));
        let last_problem = out.iter().rposition(|v| v.severity == Severity::Problem).unwrap();
        assert_eq!(out[last_problem].detector, "memory_targets", "the run-long target after the moments: {titles:?}");
    }
}
