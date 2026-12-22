//! Lane rw-geom (2026-12-21): how many of the title's one-record mesh
//! executions could be called together (event `mesh_runs`, every second).
//! The geometry passes are 6,000 to 10,000 small mesh draws a frame, each a
//! one-record `ExecuteIndirect`; a card bench put one at 0.50 µs against
//! 0.074 for a direct `DispatchMesh`, and found the program's form (mesh or
//! vertex program, counts early or late) made no difference.

use super::{Severity, Verdict, View};
use crate::payload::unpack_u32x2;
use crate::schema::EventKind;

/// A one-record mesh execution on the card (bench, µs).
const ONE_RECORD_US: f64 = 0.50;
/// A record inside one execution of many (bench, µs; records setting root
/// constants cost more: the bench's `Merged` rows).
const IN_MANY_US: f64 = 0.17;

/// One Info verdict over the run: the executions a frame and how many could
/// share an execution, with what that could save on the card.
pub fn mesh_runs(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<_> = view.events_of(EventKind::MeshRuns).filter(|e| e.p[0] > 0).collect();
    if events.is_empty() {
        return Vec::new();
    }
    let n = events.len() as f64;
    let mean = |f: &dyn Fn(&[u64; 4]) -> u64| events.iter().map(|e| f(&e.p) as f64).sum::<f64>() / n;
    let calls = mean(&|p| p[0]);
    let run = mean(&|p| p[1]);
    let constants = mean(&|p| p[2]);
    let same = mean(&|p| unpack_u32x2(p[3])[0]);
    let in_place = mean(&|p| unpack_u32x2(p[3])[1]);
    let longest = events.iter().map(|e| e.aux).max().unwrap_or(0);
    let saving = |k: f64| k * (ONE_RECORD_US - IN_MANY_US) / 1000.0;
    let mut v = Verdict::new(
        Severity::Info,
        format!(
            "{calls:.0} one-record mesh executions a frame; {run:.0} follow one of the same pipeline with nothing between \
             (up to {:.2} ms of the card if they shared executions), {in_place:.0} of them with nothing changed and the \
             record in place ({:.2} ms)",
            saving(run),
            saving(in_place)
        ),
    );
    v.what = format!(
        "a frame: {calls:.0} executions; in runs {run:.0}; at most root constants changed {constants:.0}; nothing changed \
         {same:.0}; nothing changed and the record a fixed step on {in_place:.0}; the longest run {longest}"
    );
    v.cause = format!(
        "a one-record ExecuteIndirect costs the card's command processor about {ONE_RECORD_US} µs (bench meshlet_cost), \
         a record inside one execution of many about {IN_MANY_US}: small mesh draws are bound by how they are called, not \
         by the program"
    );
    v.confidence = 0.4;
    if let (Some(a), Some(b)) = (events.first(), events.last()) {
        v.frames = (u64::from(a.frame), u64::from(b.frame));
        v.us = (a.us, b.us);
    }
    v.next.push(if in_place >= 0.2 * calls {
        "records in place are common: build the in-place merge (one ExecuteIndirect of N records read where the title \
         wrote them) first"
            .into()
    } else if constants >= 0.3 * calls {
        "root constants change between most runs' draws: records carrying their constants (the clamp pass writes them) \
         are the merge to build"
            .into()
    } else {
        "few runs: the per-call cost stays; look at the draws' own time (SPREAD) instead".into()
    });
    v.key = "speed:mesh_runs".into();
    vec![v]
}

/// A record joined to a run in one execution against a one-record
/// execution of its own (bench `meshlet_cost`: 0.48 against about 0.30 µs).
const JOINED_SAVES_US: f64 = 0.18;

/// Event `mesh_merge` (376, `MUD_MESH_MERGE`): over the seconds with the
/// switch on, the executions held and joined a frame, with what the joins
/// could save on the card; a Warning when executions were held but almost
/// none joined (the runs break: the switch does nothing).
pub fn mesh_merge(view: &View<'_>) -> Vec<Verdict> {
    let all: Vec<_> = view.events_of(EventKind::MeshMerge).collect();
    let on: Vec<_> = all.iter().filter(|e| e.aux & 1 == 1).collect();
    if on.is_empty() {
        return Vec::new();
    }
    let n = on.len() as f64;
    let mean = |i: usize| on.iter().map(|e| e.p[i] as f64).sum::<f64>() / n;
    let (held, joined, runs) = (mean(0), mean(1), mean(2));
    let longest = on.iter().map(|e| e.p[3]).max().unwrap_or(0);
    let saving = joined * JOINED_SAVES_US / 1000.0;
    let idle = held >= 100.0 && joined < 0.02 * held;
    let mut v = Verdict::new(
        if idle { Severity::Warning } else { Severity::Info },
        format!(
            "mesh executions merged (MUD_MESH_MERGE) in {} of {} seconds: {held:.0} held a frame, {joined:.0} joined a run \
             ({runs:.0} runs, the longest {longest}), up to {saving:.2} ms of the card",
            on.len(),
            all.len()
        ),
    );
    v.what = format!("a frame with the switch on: {held:.0} executions held, {joined:.0} left out by joining, {runs:.0} runs of two or more");
    v.cause = format!(
        "a record joined to a run is read by one execution of many: about {JOINED_SAVES_US} µs less of the card's command \
         processor than an execution of its own (bench meshlet_cost)"
    );
    v.confidence = 0.4;
    if let (Some(a), Some(b)) = (on.first(), on.last()) {
        v.frames = (u64::from(a.frame), u64::from(b.frame));
        v.us = (a.us, b.us);
    }
    v.next.push(if idle {
        "almost nothing joined: something is recorded between the draws (state, timing, scissors), or the records do not \
         lie a fixed step apart; read mesh_runs' counts"
            .into()
    } else {
        "judge it by the MUD_AB phases' frame times (ab_phase_end) and the card time of the geometry passes".into()
    });
    v.key = "speed:mesh_merge".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;
    use crate::payload::pack_u32x2;
    use crate::schema::EventRec;

    #[test]
    fn says_the_runs_and_what_they_could_save() {
        let e: Vec<EventRec> = (0..3u64)
            .map(|k| EventRec {
                id: k + 1,
                us: k * 1_000_000,
                frame: (k * 60) as u32,
                kind: EventKind::MeshRuns as u16,
                aux: 40,
                p: [6000, 3000, 2000, pack_u32x2(1500, 1300)],
                ..Default::default()
            })
            .collect();
        let view = View { frames: &[], events: &e, history: &[], source: Source::None, online: false };
        let v = mesh_runs(&view);
        assert_eq!(v.len(), 1);
        assert!(v[0].title.starts_with("6000 one-record mesh executions a frame; 3000 follow"), "{}", v[0].title);
        assert!(v[0].title.contains("0.99 ms"), "{}", v[0].title);
        assert!(v[0].what.contains("the longest run 40"), "{}", v[0].what);
        assert!(v[0].next[0].starts_with("records in place"), "{:?}", v[0].next);
    }

    #[test]
    fn nothing_without_events() {
        let view = View { frames: &[], events: &[], history: &[], source: Source::None, online: false };
        assert!(mesh_runs(&view).is_empty());
    }
    fn merge_event(k: u64, on: bool, p: [u64; 4]) -> EventRec {
        EventRec {
            id: k + 1,
            us: k * 1_000_000,
            frame: (k * 60) as u32,
            kind: EventKind::MeshMerge as u16,
            aux: u16::from(on),
            p,
            ..Default::default()
        }
    }

    #[test]
    fn merge_says_the_joins_of_the_seconds_on() {
        let e = vec![merge_event(0, false, [0, 0, 0, 0]), merge_event(1, true, [4000, 3000, 500, 64]), merge_event(2, true, [4000, 3000, 500, 32])];
        let view = View { frames: &[], events: &e, history: &[], source: Source::None, online: false };
        let v = mesh_merge(&view);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("in 2 of 3 seconds: 4000 held a frame, 3000 joined"), "{}", v[0].title);
        assert!(v[0].title.contains("the longest 64"), "{}", v[0].title);
        assert!(v[0].title.contains("0.54 ms"), "{}", v[0].title);
    }

    #[test]
    fn merge_warns_when_nothing_joins_and_is_quiet_when_off() {
        let e = vec![merge_event(0, true, [4000, 10, 5, 2])];
        let view = View { frames: &[], events: &e, history: &[], source: Source::None, online: false };
        assert_eq!(mesh_merge(&view)[0].severity, Severity::Warning);
        let e = vec![merge_event(0, false, [0, 0, 0, 0])];
        let view = View { frames: &[], events: &e, history: &[], source: Source::None, online: false };
        assert!(mesh_merge(&view).is_empty());
    }
}
