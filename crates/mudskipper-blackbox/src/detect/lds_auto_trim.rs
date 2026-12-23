//! The learning plan's C2 (2026-12-23): the CMAC engine's automatic group-memory trim
//! (`CMAC_LDS_AUTO_TRIM`), from its `lds_auto_trim` (865) events. Each event holds the run's
//! counts so far, over fresh translations only (a translation the disk cache served does not
//! run the pass), so the last one is the run's; the events come only while the trim is on.

use super::{Severity, Verdict, View};
use crate::payload::learning::LdsAutoTrim;
use crate::schema::EventKind;

/// Fresh compute translations with group memory after which a trim that took none looks dead.
pub const DEAD_AFTER: u64 = 200;

/// The trim's line (info), a warning when it took nothing over [`DEAD_AFTER`] programs, and one
/// when the card was lost in a run with trimmed programs.
pub fn lds_auto_trim(view: &View<'_>) -> Vec<Verdict> {
    let Some(last) = view.events_of(EventKind::LdsAutoTrim).max_by_key(|e| (LdsAutoTrim::of(e).examined, e.id)) else {
        return Vec::new();
    };
    let t = LdsAutoTrim::of(last);
    let no_gain = view.note(last.id).and_then(no_gain_of);
    let maker = if t.amd { "AMD" } else { "another maker's" };
    let mut out = Vec::new();
    let mut v = Verdict::new(
        Severity::Info,
        format!("C2 on: {} of {} programs with group memory trimmed, {} KiB saved", t.trimmed, t.examined, t.kib_saved),
    );
    v.what = format!(
        "Over this run's fresh translations ({maker} card's model): {} trimmed, {} kept whole for an index it could not bound, \
         one past the declared size or a pointer use it did not know{}; the top program {:016x} went from {} to {} groups a \
         unit, the second from {} to {}. A warm run (translations from the disk cache) shows about 0.",
        t.trimmed,
        t.kept,
        no_gain.map_or_else(String::new, |n| format!(", {n} left alone because no more groups would fit")),
        t.top,
        t.top_before,
        t.top_after,
        t.second_before,
        t.second_after
    );
    v.cause = "CMAC_LDS_AUTO_TRIM on: compute programs' unused group memory is laid out again where an occupancy model \
               says more groups then fit"
        .into();
    v.confidence = 0.9;
    v.frames = (u64::from(last.frame), u64::from(last.frame));
    v.us = (last.us, last.us);
    v.events.push(last.id);
    v.key = "learning:lds_auto_trim".into();
    out.push(v);
    if t.trimmed == 0 && t.examined >= DEAD_AFTER {
        let mut w = Verdict::new(Severity::Warning, format!("C2 on but nothing trimmed over {} fresh programs", t.examined));
        w.what = "The automatic group-memory trim looked at many programs and trimmed none: the pass may be dead.".into();
        w.cause = "every index unbounded or escaping, or the occupancy model never sees a gain on this card".into();
        w.confidence = 0.6;
        w.events.push(last.id);
        w.next.push("look at the log's cmac_shader::lds_trim lines and the meta shader.lds_auto_trim.counts".into());
        w.key = "learning:lds_auto_trim:dead".into();
        out.push(w);
    }
    if t.trimmed > 0
        && let Some(lost) = view.events_of(EventKind::DeviceLostContext).next()
    {
        let mut w = Verdict::new(Severity::Warning, format!("the card was lost in a run with {} trimmed programs", t.trimmed));
        w.what = "A lost card in a run where the automatic group-memory trim changed programs: one of them may be the cause.".into();
        w.cause = "a driver fault with a trimmed program's group memory (not shown: the trim is exact by construction)".into();
        w.confidence = 0.3;
        w.events.extend([last.id, lost.id]);
        w.frames = (u64::from(lost.frame), u64::from(lost.frame));
        w.next.push("run again with CMAC_LDS_AUTO_TRIM=0; if the loss goes, report the meta shader.lds_auto_trim.top".into());
        w.key = "learning:lds_auto_trim:lost".into();
        out.push(w);
    }
    out
}

/// The `NoGain` count in an 865 event's note (`no_gain=N; ...`).
fn no_gain_of(note: &str) -> Option<u64> {
    note.strip_prefix("no_gain=")?.split(';').next()?.trim().parse().ok()
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;
    use crate::schema::EventRec;

    fn rec(id: u64, kind: EventKind, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id, us: id * 1000, frame: id as u32, kind: kind as u16, aux, p, ..Default::default() }
    }

    fn trim(trimmed: u64, examined: u64) -> EventRec {
        let e = LdsAutoTrim { amd: true, trimmed, examined, kib_saved: 3, kept: 4, top: 0xabc, top_before: 28, top_after: 51, ..Default::default() };
        let (aux, p) = e.event();
        rec(examined, EventKind::LdsAutoTrim, aux, p)
    }

    fn run(events: &[EventRec]) -> Vec<Verdict> {
        lds_auto_trim(&View { frames: &[], events, history: &[], source: Source::None, online: false })
    }

    #[test]
    fn the_last_counts_make_the_line() {
        assert!(run(&[]).is_empty(), "no event: the trim was off");
        let v = run(&[trim(1, 10), trim(2, 30)]);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("2 of 30 programs"), "{}", v[0].title);
        assert!(v[0].what.contains("0000000000000abc went from 28 to 51"), "{}", v[0].what);
    }

    #[test]
    fn a_dead_pass_and_a_lost_card_warn() {
        let v = run(&[trim(0, DEAD_AFTER - 1)]);
        assert_eq!(v.len(), 1, "too few programs to call it dead");
        let v = run(&[trim(0, DEAD_AFTER)]);
        assert!(v.len() == 2 && v[1].severity == Severity::Warning && v[1].key.ends_with(":dead"));
        let lost = rec(9999, EventKind::DeviceLostContext, 0, [0; 4]);
        let v = run(&[trim(3, 40), lost]);
        assert!(v.len() == 2 && v[1].key.ends_with(":lost"), "{v:?}");
        assert_eq!(no_gain_of("no_gain=12; examined 40"), Some(12));
        assert_eq!(no_gain_of("other"), None);
    }
}
