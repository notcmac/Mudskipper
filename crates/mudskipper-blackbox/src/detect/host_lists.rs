//! Lane idle-timing (2026-12-23, idle-gap plan M2): the title's host lists a
//! frame in normal play, from the CMAC engine's `host_lists` events (905,
//! the GPU crate's `rec::line`, every run): how many went to the card, how
//! many of those held barriers alone, and how many runs of two or more such
//! lists stood next to each other in a submission. A join of thin
//! barrier-only lists is worth trying only where the boundaries times their
//! cost reach 0.3 ms a frame and [`RUNS_WORTH`] or more runs stand a frame.
//! Windows with `CMAC_DEBUG_EXTRA_LISTS` (the switch bit) are told apart:
//! their fps against the others' is what one boundary costs.

use super::{Severity, Verdict, View};
use crate::schema::{AUX_FRAMES, AUX_SWITCH, EventKind, EventRec};

/// Runs of barrier-only lists next to each other a frame from which a fold
/// of them may pay (idle-gap plan M2).
pub const RUNS_WORTH: f64 = 20.0;

/// The windows' fields a frame, weighed by their frames: submitted, left
/// out, extra, barriers alone, runs; the longest run; the frames.
fn sums(windows: &[&EventRec]) -> ([f64; 5], u64, u64) {
    let frames: u64 = windows.iter().map(|e| u64::from(e.aux & AUX_FRAMES)).sum();
    let mut out = [0.0; 5];
    let mut longest = 0;
    for e in windows {
        let w = f64::from(e.aux & AUX_FRAMES);
        let lo = |v: u64| (v & 0xFFFF_FFFF) as f64 / 10.0;
        let hi = |v: u64| (v >> 32) as f64 / 10.0;
        for (o, v) in out.iter_mut().zip([lo(e.p[0]), lo(e.p[1]), hi(e.p[1]), lo(e.p[2]), lo(e.p[3])]) {
            *o += v * w;
        }
        longest = longest.max(e.p[3] >> 32);
    }
    (out.map(|v| v / frames.max(1) as f64), longest, frames)
}

/// One verdict over the windows without the extra lists (info; a warning
/// where [`RUNS_WORTH`] runs or more stood a frame), and one over those with
/// them.
pub fn host_lists(view: &View<'_>) -> Vec<Verdict> {
    let all: Vec<&EventRec> = view.events_of(EventKind::HostLists).filter(|e| e.aux & AUX_FRAMES > 0).collect();
    let mut out = Vec::new();
    for extra in [false, true] {
        let windows: Vec<&EventRec> = all.iter().copied().filter(|e| (e.aux & AUX_SWITCH != 0) == extra).collect();
        let (Some(first), Some(last)) = (windows.first(), windows.last()) else {
            continue;
        };
        let ([submitted, left, added, barriers, runs], longest, frames) = sums(&windows);
        let sent = submitted - left;
        let severity = if !extra && runs >= RUNS_WORTH { Severity::Warning } else { Severity::Info };
        let mut v = Verdict::new(
            severity,
            format!(
                "host lists a frame{}: {sent:.1} of the title's sent ({left:.1} left out), {barriers:.1} with barriers alone, \
                 {runs:.2} runs of 2 or more of those (the longest {longest})",
                if extra { format!(" with {added:.0} extra lists (CMAC_DEBUG_EXTRA_LISTS)") } else { String::new() }
            ),
        );
        v.what = format!(
            "Over {frames} frames in {} windows: the title's host lists submissions had {submitted:.1} a frame, {left:.1} of \
             them left out with nothing but state recorded, {sent:.1} sent; of those {barriers:.1} held barriers alone, in \
             {runs:.2} runs of 2 or more next to each other among a submission's title lists, the longest {longest}{}.",
            windows.len(),
            if added > 0.0 { format!("; {added:.1} empty lists were added a frame") } else { String::new() }
        );
        v.cause = if extra {
            "CMAC_DEBUG_EXTRA_LISTS added empty lists to every frame's first title submission: compare this window's fps with \
             a run without it; the loss over the lists added is one list boundary's cost on this card"
                .into()
        } else if runs >= RUNS_WORTH {
            "many submissions hold thin barrier-only title lists side by side: each is a list boundary the card changes over".into()
        } else {
            "few barrier-only title lists stand side by side: a join of them saves little".into()
        };
        v.confidence = 0.8;
        v.frames = (u64::from(first.frame), u64::from(last.frame));
        v.us = (first.us, last.us);
        v.next.push(
            "one boundary's cost: a standing run with CMAC_DEBUG_EXTRA_LISTS=64 against one without; worth a join only where \
             sent lists times that cost pass 0.3 ms a frame"
                .into(),
        );
        v.key = if extra { "speed:host_lists:extra".into() } else { "speed:host_lists".into() };
        out.push(v);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;

    fn rec(id: u64, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id, us: id * 1000, frame: id as u32, kind: EventKind::HostLists as u16, aux, text: 0, p, ..Default::default() }
    }

    fn view(e: &[EventRec]) -> Vec<Verdict> {
        host_lists(&View { frames: &[], events: e, history: &[], source: Source::None, online: false })
    }

    #[test]
    fn plain_and_extra_windows_are_told_apart() {
        let e = [
            // 100 frames: 200.0 submitted, 30.0 left out, 15.0 barriers alone, 4.0 runs, longest 5.
            rec(1, 100, [2000, 300, 150, 40 | 5 << 32]),
            // 300 frames: 220.0 submitted, 50.0 left out, 25.0 barriers alone, 24.0 runs, longest 3.
            rec(2, 300, [2200, 500, 250, 240 | 3 << 32]),
            // Extra lists on: 64 added.
            rec(3, 200 | AUX_SWITCH, [2000, 300 | 640 << 32, 150, 40 | 2 << 32]),
        ];
        let v = view(&e);
        assert_eq!(v.len(), 2);
        // (200·100 + 220·300) / 400 = 215.0; left 45.0; sent 170.0; barriers 22.5; runs 19.0.
        assert!(v[0].title.contains("170.0 of the title's sent (45.0 left out), 22.5 with barriers alone, 19.00 runs"), "{}", v[0].title);
        assert!(v[0].title.contains("(the longest 5)"), "{}", v[0].title);
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[1].title.contains("with 64 extra lists"), "{}", v[1].title);
        assert_eq!(v[1].key, "speed:host_lists:extra");
    }

    #[test]
    fn many_runs_warn_and_nothing_says_nothing() {
        let v = view(&[rec(1, 100, [2000, 0, 600, 250 | 4 << 32])]);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(view(&[]).is_empty());
        assert!(view(&[rec(1, 0, [2000, 0, 600, 250])]).is_empty());
    }
}
