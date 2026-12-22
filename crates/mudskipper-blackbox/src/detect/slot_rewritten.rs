//! `slot_rewritten` (2026-12-18): per-draw descriptor slots the title
//! rewrote between a list's submit and its translation, from the GPU
//! crate's `MUD_SNAPSHOT_SRV_TABLES` ([`EventKind::SlotRewritten`],
//! [`EventKind::SnapTally`]). A draw that read such a slot drew a whole
//! object with another object's per-draw data (broken mesh, black) or none
//! (invisible). The verdict names the programs that read them and says
//! how many tables the snapshot covered and how many it did not.

use std::collections::BTreeMap;

use super::{Severity, Step, Verdict, View};
use crate::payload::unpack_u32x2;
use crate::schema::{EventKind, StrId};

/// The verdict's title.
pub const TITLE: &str = "Per-draw data slot changed under a pending list — whole objects drawn with another object's data";

/// The detector.
pub fn slot_rewritten(view: &View<'_>) -> Vec<Verdict> {
    let rewrites: Vec<_> = view.events_of(EventKind::SlotRewritten).collect();
    let tallies: Vec<_> = view.events_of(EventKind::SnapTally).collect();
    if rewrites.is_empty() && tallies.is_empty() {
        return Vec::new();
    }
    let made: u64 = tallies.iter().map(|e| e.p[0]).sum();
    let differed: u64 = tallies.iter().map(|e| e.p[1]).sum();
    let compared: u64 = tallies.iter().map(|e| unpack_u32x2(e.p[2])[0]).sum();
    let uncovered: u64 = tallies.iter().map(|e| unpack_u32x2(e.p[3])[0]).sum();
    let cbv: u64 = tallies.iter().map(|e| unpack_u32x2(e.p[3])[1]).sum();
    let on = tallies.last().is_none_or(|e| e.aux & 1 != 0);
    // The programs that read rewritten slots, by count.
    let mut programs: BTreeMap<String, u64> = BTreeMap::new();
    for e in &rewrites {
        let name = view.string(StrId(e.text)).map_or_else(|| format!("program {:016x}", e.p[3]), str::to_string);
        *programs.entry(name).or_default() += 1;
    }
    let mut by_count: Vec<(String, u64)> = programs.into_iter().collect();
    by_count.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let named: Vec<String> = by_count.iter().take(6).map(|(n, c)| format!("{n} ({c})")).collect();
    let left = uncovered + cbv;
    let severity = if left > 0 || !on {
        Severity::Problem
    } else if made > 0 {
        Severity::Info
    } else {
        Severity::Warning
    };
    let mut v = Verdict::new(severity, TITLE);
    v.what = format!(
        "{differed} descriptor records changed between a list's submit and its translation in {compared} tables compared; \
         {made} tables made from the records as submitted (MUD_SNAPSHOT_SRV_TABLES {}); {uncovered} changed tables not covered \
         (unordered views, picked by index, wider than 16 slots); {cbv} sampled constant-buffer tables changed (1 in 32 looked at). \
         Programs that read rewritten slots: {}.",
        if on { "on" } else { "off" },
        if named.is_empty() { "not recorded".to_string() } else { named.join(", ") }
    );
    v.cause = "deferred translation reads per-draw descriptor slots 10-22 ms after the title submitted the list; the title's frame \
               allocator had written them for its next frame meanwhile"
        .into();
    v.confidence = if rewrites.is_empty() { 0.6 } else { 0.8 };
    let first = rewrites.first().map(|e| (e.us, e.frame)).or_else(|| tallies.first().map(|e| (e.us, e.frame))).unwrap_or_default();
    let last = rewrites.last().map(|e| (e.us, e.frame)).max(tallies.last().map(|e| (e.us, e.frame))).unwrap_or_default();
    v.frames = (first.1.into(), last.1.into());
    v.us = (first.0, last.0);
    for e in rewrites.iter().take(8) {
        v.events.push(e.id);
        let name = view.string(StrId(e.text)).unwrap_or("a program");
        v.steps.push(Step {
            us: e.us,
            frame: e.frame.into(),
            text: format!("slot {} (entry byte {}) went from view {:#x} to {:#x}, read by {name}", e.p[0], e.aux, e.p[1], e.p[2]),
        });
    }
    if !on {
        v.next.push("MUD_SNAPSHOT_SRV_TABLES was 0: leave it unset (on) so these tables are made from the records as submitted".into());
    }
    if uncovered > 0 {
        v.next.push("Tables with unordered views, picked by index or wider than 16 slots also changed: widen draw/srv_snap.rs SLOTS or cover them".into());
    }
    if cbv > 0 {
        v.next.push("Constant-buffer tables (made afresh from the title's records at translation) changed too: make them from the snapshot as well".into());
    }
    v.key = "draw:slot_rewritten".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;
    use crate::payload::pack_u32x2;
    use crate::schema::EventRec;

    fn ev(id: u64, frame: u32, kind: EventKind, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id, us: u64::from(frame) * 16_000, frame, kind: kind as u16, aux, p, ..EventRec::default() }
    }

    fn run(e: &[EventRec]) -> Vec<Verdict> {
        slot_rewritten(&View { frames: &[], events: e, history: &[], source: Source::None, online: false })
    }

    #[test]
    fn nothing_without_events() {
        assert!(run(&[]).is_empty());
    }

    #[test]
    fn covered_rewrites_are_info_with_counts() {
        let e = [
            ev(1, 10, EventKind::SlotRewritten, 64, [1200, 1 << 32 | 5, 1 << 32 | 9, 0xabc]),
            ev(2, 60, EventKind::SnapTally, 1, [40, 55, pack_u32x2(900, 80), 0]),
        ];
        let v = run(&e);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Info);
        assert_eq!(v[0].title, TITLE);
        assert!(v[0].what.contains("55 descriptor records") && v[0].what.contains("40 tables made"), "{}", v[0].what);
        assert!(v[0].what.contains("program 0000000000000abc (1)"), "{}", v[0].what);
        assert!(v[0].steps[0].text.contains("slot 1200 (entry byte 64)"), "{}", v[0].steps[0].text);
        assert_eq!(v[0].events, vec![1]);
        assert_eq!(v[0].frames, (10, 60));
    }

    #[test]
    fn tables_left_uncovered_are_a_problem() {
        let e = [ev(1, 5, EventKind::SnapTally, 1, [3, 9, pack_u32x2(50, 4), pack_u32x2(2, 1)])];
        let v = run(&e);
        assert_eq!(v[0].severity, Severity::Problem);
        assert_eq!(v[0].next.len(), 2);
        assert!(v[0].what.contains("2 changed tables not covered") && v[0].what.contains("1 sampled"), "{}", v[0].what);
    }
}
